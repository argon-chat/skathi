using System.Collections.Immutable;
using System.Text;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;

namespace Skathi.Generators;

internal sealed partial class ModuleWriter(INamedTypeSymbol module, CancellationToken token)
{
    private static readonly DiagnosticDescriptor InvalidModule = Rule("SKA001", "Invalid Skathi module");
    private static readonly DiagnosticDescriptor InvalidName = Rule("SKA002", "Invalid JavaScript name");
    internal static readonly DiagnosticDescriptor Duplicate = Rule("SKA003", "Duplicate native declaration");
    private static readonly DiagnosticDescriptor Overload = Rule("SKA004", "Ambiguous exported overload");
    private static readonly DiagnosticDescriptor Signature = Rule("SKA005", "Invalid native handler signature");
    private static readonly DiagnosticDescriptor Unsupported = Rule("SKA006", "Unsupported native value");
    private static readonly DiagnosticDescriptor InvalidRecord = Rule("SKA007", "Invalid native record");

    private static DiagnosticDescriptor Rule(string id, string title) =>
        new(id, title, "{0}", "Skathi", DiagnosticSeverity.Error, isEnabledByDefault: true);

    private static readonly SymbolDisplayFormat Qualified = SymbolDisplayFormat.FullyQualifiedFormat
        .WithMiscellaneousOptions(SymbolDisplayFormat.FullyQualifiedFormat.MiscellaneousOptions |
            SymbolDisplayMiscellaneousOptions.IncludeNullableReferenceTypeModifier);

    private const string Keywords = " await break case catch class const continue debugger delete do else enum "
        + "export extends false finally for function if implements import in instanceof interface let new "
        + "null package private protected public return static super switch this throw true try typeof var "
        + "void while with yield ";

    private readonly ImmutableArray<Diagnostic>.Builder diagnostics = ImmutableArray.CreateBuilder<Diagnostic>();
    private readonly Dictionary<string, string> exports = new(StringComparer.Ordinal);
    private readonly HashSet<string> events = new(StringComparer.Ordinal);
    private readonly StringBuilder mappings = new();
    private readonly StringBuilder handlers = new();
    private readonly StringBuilder records = new();
    private readonly StringBuilder declarations = new();
    private bool awaitsVoid;

    internal static string CSharp(ITypeSymbol type) => type.ToDisplayString(Qualified);
    private static string Escape(string name) => SyntaxFacts.GetKeywordKind(name) == SyntaxKind.None ? name : "@" + name;
    private static string Quote(string text) => SymbolDisplay.FormatLiteral(text, true);
    private static bool Letter(char c) => c is >= 'a' and <= 'z' or >= 'A' and <= 'Z';
    private static bool Digit(char c) => c is >= '0' and <= '9';
    private static bool Identifier(string text) => text.Length > 0 && !Digit(text[0])
        && text.All(c => Letter(c) || Digit(c) || c is '$' or '_') && !Keywords.Contains(" " + text + " ");

    private static string Camel(string name)
    {
        if (name.Length == 0 || !char.IsUpper(name[0])) return name;
        int length = 1;
        while (length < name.Length && char.IsUpper(name[length])
            && (length + 1 == name.Length || !char.IsLower(name[length + 1])))
            length++;
        return name.Substring(0, length).ToLowerInvariant() + name.Substring(length);
    }

    private static bool Is(AttributeData attribute, string metadataName) =>
        attribute.AttributeClass is { } type && type.MetadataName == metadataName
            && type.ContainingNamespace.ToDisplayString() == "Skathi";

    internal static AttributeData? Attribute(ISymbol symbol, string metadataName) =>
        symbol.GetAttributes().FirstOrDefault(attribute => Is(attribute, metadataName));

    private static string? Name(AttributeData attribute) =>
        attribute.ConstructorArguments.Length == 1 ? attribute.ConstructorArguments[0].Value as string : null;

    private void Error(DiagnosticDescriptor rule, ISymbol symbol, string message, AttributeData? attribute = null)
    {
        var location = attribute?.ApplicationSyntaxReference?.GetSyntax(token).GetLocation()
            ?? symbol.Locations.FirstOrDefault(l => l.IsInSource) ?? module.Locations.FirstOrDefault();
        diagnostics.Add(Diagnostic.Create(rule, location, message));
    }

    internal (string Hint, string? Source, ImmutableArray<Diagnostic> Diagnostics) Generate(
        AttributeData attribute, TypeDeclarationSyntax declaration)
    {
        var fullName = CSharp(module);
        var hint = fullName.Substring("global::".Length).Replace("@", "") + ".Skathi.g.cs";
        if (declaration is not ClassDeclarationSyntax || !declaration.Modifiers.Any(SyntaxKind.PartialKeyword)
            || module.IsAbstract || module.IsGenericType || module.IsFileLocal || module.ContainingType is not null)
        {
            Error(InvalidModule, module, "Use a top-level, non-generic, non-abstract partial class for a native module.");
            return (hint, null, diagnostics.ToImmutable());
        }

        string name = Name(attribute) ?? "";
        if (module.GetMembers("SkathiTypeScript").FirstOrDefault() is { } memberName)
        {
            Error(InvalidModule, memberName, "Rename this member. SkathiTypeScript holds the module's generated declarations.");
            return (hint, null, diagnostics.ToImmutable());
        }
        if (name.Length == 0 || !name.All(c => Letter(c) || Digit(c) || c is '_' or '-' or '.' or '/'))
            Error(InvalidName, module, "Use a bare module name with letters, digits, '-', '_', '.' or '/'.", attribute);

        var constructors = module.InstanceConstructors.Where(ctor => ctor.DeclaredAccessibility is
            Accessibility.Public or Accessibility.Internal).ToList();
        string create = "throw new global::System.InvalidOperationException()";
        if (constructors.Count != 1 || constructors[0].Parameters.Any(p => p.RefKind != RefKind.None
            || p.Type.IsRefLikeType || p.Type.TypeKind is TypeKind.Pointer or TypeKind.FunctionPointer)
            || module.GetMembers().Any(member => member is IPropertySymbol { IsRequired: true } or IFieldSymbol { IsRequired: true }))
            Error(InvalidModule, module, "Provide one public or internal constructor with service parameters and move required members into it.");
        else
        {
            var services = constructors[0].Parameters.Select(parameter =>
                "global::Microsoft.Extensions.DependencyInjection.ServiceProviderServiceExtensions.GetRequiredService<"
                + CSharp(parameter.Type.WithNullableAnnotation(NullableAnnotation.NotAnnotated)) + ">(services)");
            create = $"new {fullName}({string.Join(", ", services)})";
        }

        foreach (var member in module.GetMembers().OfType<IMethodSymbol>())
        {
            token.ThrowIfCancellationRequested();
            var function = Attribute(member, "SkathiFunctionAttribute");
            var task = Attribute(member, "SkathiTaskAttribute");
            if (function is not null && task is not null)
                Error(Signature, member, "Choose either SkathiFunction or SkathiTask.");
            else if ((function ?? task) is { } export)
                Method(member, export, task is not null);
        }

        foreach (var item in module.GetAttributes())
            if (Is(item, "SkathiEventAttribute`1"))
                Event(item);
        if (events.Count == 0) EventTypes("never", "never");

        var types = $"declare module {Quote("native:" + name)} {{\n{records}  export const available: boolean;\n{declarations}}}\n";
        string contract = $"global::Skathi.ISkathiModule<{fullName}>";
        string scope = module.ContainingNamespace.IsGlobalNamespace ? ""
            : $"namespace {module.ContainingNamespace.ToDisplayString()};\n\n";
        string source = $$"""
            // <auto-generated/>
            #nullable enable
            {{scope}}partial class {{Escape(module.Name)}} : {{contract}}
            {
                /// <summary>TypeScript declarations for this native module.</summary>
                public const string SkathiTypeScript = {{Quote(types)}};

                static string {{contract}}.ModuleName => {{Quote(name)}};
                static {{fullName}} {{contract}}.Create(global::System.IServiceProvider services) =>
                    {{create}};

                void {{contract}}.Configure(global::Skathi.SkathiModuleBuilder module)
                {
            {{mappings}}{{handlers}}{{(awaitsVoid ? AwaitResult : "")}}    }
            }

            """;
        return (hint, source, diagnostics.ToImmutable());
    }

    private const string AwaitResult = """

                static async global::System.Threading.Tasks.ValueTask<global::System.ValueTuple> AwaitResult(global::System.Threading.Tasks.ValueTask task)
                {
                    await task.ConfigureAwait(false);
                    return default;
                }

        """;

    private void Method(IMethodSymbol method, AttributeData attribute, bool task)
    {
        string name = Name(attribute) ?? Camel(method.Name);
        if (!Identifier(name) || name is "available" or "on" or "off" or "default" or "then" or "__esModule")
        {
            Error(InvalidName, method, $"'{name}' is not a usable export. Specify a non-reserved JavaScript identifier on the attribute.", attribute);
            return;
        }
        if (exports.TryGetValue(name, out var previous))
        {
            Error(previous == method.Name ? Overload : Duplicate, method,
                $"'{name}' is already exported. Give each method a distinct name on its attribute.", attribute);
            return;
        }
        exports.Add(name, method.Name);

        if (method.MethodKind != MethodKind.Ordinary || method.IsGenericMethod || method.ReturnsByRef
            || method.ReturnsByRefReadonly || method.Parameters.Any(p => p.RefKind != RefKind.None || p.IsParams || p.HasExplicitDefaultValue))
        {
            Error(Signature, method, "Use an ordinary non-generic method with by-value parameters. Use nullable types for optional arguments.");
            return;
        }

        var result = method.ReturnType;
        var awaited = result as INamedTypeSymbol;
        bool awaitable = awaited?.ContainingNamespace?.ToDisplayString() == "System.Threading.Tasks"
            && awaited.Name is "Task" or "ValueTask" && awaited.Arity <= 1;
        if (task != awaitable || method.IsAsync && method.ReturnsVoid
            || task && result.NullableAnnotation == NullableAnnotation.Annotated)
        {
            Error(Signature, method, "Use SkathiTask for a non-null Task or ValueTask, and SkathiFunction for synchronous methods.");
            return;
        }

        var arguments = new List<string>();
        var parameters = new List<(string Name, string Type, bool Optional)>();
        bool scoped = false, cancellable = false;
        foreach (var parameter in method.Parameters)
        {
            switch (CSharp(parameter.Type))
            {
                case "global::Skathi.SkathiCaller":
                    arguments.Add("call.Caller");
                    break;
                case "global::System.IServiceProvider":
                    scoped = true;
                    arguments.Add("call.Services");
                    break;
                case "global::System.Threading.CancellationToken":
                    if (!task)
                    {
                        Error(Signature, parameter, "Move the CancellationToken to a SkathiTask method.");
                        return;
                    }
                    cancellable = true;
                    arguments.Add("call.CancellationToken");
                    break;
                default:
                    if (Map(parameter.Type, parameter) is not { } input) return;
                    arguments.Add($"call.Next({input.Codec})");
                    string label = parameter.Name;
                    if (!Identifier(label))
                    {
                        label = $"arg{parameter.Ordinal + 1}";
                        while (method.Parameters.Any(p => p.Name == label)) label += "Value";
                    }
                    parameters.Add((label, input.Type, input.Optional));
                    break;
            }
        }

        bool empty = method.ReturnsVoid || task && awaited!.Arity == 0;
        if (task && !empty) result = awaited!.TypeArguments[0];
        var output = empty ? new Mapping("global::Skathi.SkathiCodec.Void", "void") : Map(result, method);
        if (output is null) return;
        if (output.InputOnly)
        {
            Error(Unsupported, method, "Use HostFile only in parameters. Return the file content or metadata.");
            return;
        }

        string target = method.IsStatic ? CSharp(module) : "this";
        string invoke = $"{target}.{Escape(method.Name)}({string.Join(", ", arguments)})";
        if (task)
        {
            if (awaited!.Name == "Task")
            {
                string args = empty ? "" : $"<{CSharp(result)}>";
                invoke = $"new global::System.Threading.Tasks.ValueTask{args}({invoke})";
            }
            if (empty)
            {
                awaitsVoid = true;
                invoke = $"AwaitResult({invoke})";
            }
        }
        else if (empty) invoke = $"{{ {invoke}; return default(global::System.ValueTuple); }}";

        handlers.Append("        module.").Append(task ? "Task" : "Function").Append('(').Append(Quote(name))
            .Append(", ").Append(parameters.Count).Append(", call => ").Append(invoke).Append(", ").Append(output.Codec);
        if (scoped) handlers.Append(", scoped: true");
        if (cancellable) handlers.Append(", cancellable: true");
        handlers.Append(");\n");

        int required = parameters.FindLastIndex(p => !p.Optional);
        var signature = parameters.Select((p, index) => p.Name + (index > required ? "?: " : ": ") + p.Type);
        declarations.Append("  export function ").Append(name).Append('(').Append(string.Join(", ", signature))
            .Append("): ").Append(task ? $"Promise<{output.Type}>" : output.Type).Append(";\n");
    }

    private void Event(AttributeData item)
    {
        string name = Name(item) ?? "";
        if (string.IsNullOrWhiteSpace(name) || name.Any(char.IsControl))
            Error(InvalidName, module, "Use a non-empty event name without control characters.", item);
        else if (!events.Add(name))
            Error(Duplicate, module, $"Event '{name}' is declared twice. Remove one SkathiEvent attribute.", item);
        else if (Map(item.AttributeClass!.TypeArguments[0], module) is { } mapping)
        {
            if (mapping.InputOnly)
            {
                Error(Unsupported, module, "Use HostFile only in parameters. Send file content or metadata in events.", item);
                return;
            }
            handlers.Append("        module.Event(").Append(Quote(name)).Append(", ").Append(mapping.Codec).Append(");\n");
            EventTypes(Quote(name), mapping.Type);
        }
    }

    private void EventTypes(string name, string type)
    {
        string parameters = $"(event: {name}, handler: (data: {type}) => void)";
        declarations.Append("  export function on").Append(parameters).Append(": () => void;\n")
            .Append("  export function off").Append(parameters).Append(": void;\n");
    }
}
