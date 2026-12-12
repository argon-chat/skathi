using System.Collections.Immutable;
using System.Text;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp.Syntax;

namespace Skathi.Generators;

[Generator(LanguageNames.CSharp)]
public sealed class ModuleGenerator : IIncrementalGenerator
{
    public void Initialize(IncrementalGeneratorInitializationContext context)
    {
        var modules = context.SyntaxProvider.ForAttributeWithMetadataName("Skathi.SkathiModuleAttribute",
            static (node, token) => node is TypeDeclarationSyntax,
            static (input, token) => new ModuleWriter((INamedTypeSymbol)input.TargetSymbol, token)
                .Generate(input.Attributes[0], (TypeDeclarationSyntax)input.TargetNode));

        context.RegisterSourceOutput(modules, static (output, module) =>
        {
            foreach (var diagnostic in module.Diagnostics)
                output.ReportDiagnostic(diagnostic);
        });

        var bindings = modules.Where(static module => module.Source is not null)
            .Select(static (module, token) => (module.Hint, Source: module.Source!))
            .WithTrackingName("SkathiBindings");
        context.RegisterSourceOutput(bindings, static (output, module) =>
            output.AddSource(module.Hint, module.Source));

        var uses = context.SyntaxProvider.CreateSyntaxProvider(
            static (node, token) => node is InvocationExpressionSyntax
            {
                Expression: MemberAccessExpressionSyntax { Name: GenericNameSyntax { Identifier.ValueText: "Module" } },
                ArgumentList.Arguments.Count: 0
            }, static (input, token) => Registration(input, token))
            .Where(static use => use.Type is not null);
        context.RegisterSourceOutput(uses.Collect(), static (output, registrations) => Metadata(output, registrations));
    }

    private static (string? Type, string? Name, Location? Location) Registration(GeneratorSyntaxContext input, CancellationToken token)
    {
        var call = (InvocationExpressionSyntax)input.Node;
        var access = (MemberAccessExpressionSyntax)call.Expression;
        var typeArguments = ((GenericNameSyntax)access.Name).TypeArgumentList.Arguments;
        if (typeArguments.Count != 1
            || input.SemanticModel.GetTypeInfo(access.Expression, token).Type?.ToDisplayString() != "Skathi.SkathiBuilder"
            || input.SemanticModel.GetTypeInfo(typeArguments[0], token).Type is not INamedTypeSymbol type)
            return default;

        var attribute = ModuleWriter.Attribute(type, "SkathiModuleAttribute");
        if (attribute is null || attribute.ConstructorArguments.Length != 1) return default;
        return (ModuleWriter.CSharp(type), attribute.ConstructorArguments[0].Value as string,
            attribute.ApplicationSyntaxReference?.GetSyntax(token).GetLocation() ?? call.GetLocation());
    }

    private static void Metadata(SourceProductionContext output,
        ImmutableArray<(string? Type, string? Name, Location? Location)> registrations)
    {
        var names = new SortedDictionary<string, string>(StringComparer.Ordinal);
        foreach (var use in registrations)
        {
            if (use.Name is null || use.Type is null) continue;
            if (names.TryGetValue(use.Name, out var previous) && previous != use.Type)
                output.ReportDiagnostic(Diagnostic.Create(ModuleWriter.Duplicate, use.Location,
                    $"Two modules use 'native:{use.Name}'. Choose a distinct SkathiModule name."));
            names[use.Name] = use.Type;
        }
        if (names.Count == 0) return;

        var code = new StringBuilder();
        foreach (var type in names.Values)
            code.Append("[assembly: global::System.Reflection.AssemblyMetadata(\"Skathi.NativeTypes\", ")
                .Append(type).Append(".SkathiTypeScript)]\n");
        output.AddSource("Skathi.NativeTypes.g.cs", code.ToString());
    }
}
