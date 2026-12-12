using System.Text;
using Microsoft.CodeAnalysis;

namespace Skathi.Generators;

internal sealed partial class ModuleWriter
{
    private sealed class Mapping(string codec, string type, bool optional = false, bool inputOnly = false)
    {
        internal string Codec => codec;
        internal string Type => type;
        internal bool Optional => optional;
        internal bool InputOnly => inputOnly;
    }

    private readonly Dictionary<string, Mapping> values = new(StringComparer.Ordinal);
    private readonly HashSet<string> visiting = new(StringComparer.Ordinal);
    private readonly HashSet<string> aliases = new(StringComparer.Ordinal)
    {
        "File", "Promise", "Uint8Array", "any", "bigint", "boolean", "never", "number", "object", "string", "symbol", "undefined", "unknown"
    };

    private Mapping? Map(ITypeSymbol type, ISymbol use)
    {
        token.ThrowIfCancellationRequested();
        string key = CSharp(type);
        if (values.TryGetValue(key, out var cached)) return cached;
        if (visiting.Count >= 126 || !visiting.Add(key))
        {
            Error(InvalidRecord, use, $"'{key}' introduces recursive or deeply nested data. Replace the nested value with an ID.");
            return null;
        }
        try
        {
            var mapping = Describe(type, use);
            if (mapping is null) return null;
            string local = $"codec{values.Count}";
            mappings.Append("        var ").Append(local).Append(" = ").Append(mapping.Codec).Append(";\n");
            var value = new Mapping(local, mapping.Type, mapping.Optional, mapping.InputOnly);
            values.Add(key, value);
            return value;
        }
        finally
        {
            visiting.Remove(key);
        }
    }

    private Mapping? Describe(ITypeSymbol type, ISymbol use)
    {
        const string factory = "global::Skathi.SkathiCodec";
        if (type is INamedTypeSymbol { OriginalDefinition.SpecialType: SpecialType.System_Nullable_T } nullable)
        {
            var value = Map(nullable.TypeArguments[0], use);
            return value is null ? null : new Mapping($"{factory}.Nullable({value.Codec})", value.Type + " | null", true, value.InputOnly);
        }
        if (type.IsReferenceType && type.NullableAnnotation == NullableAnnotation.Annotated)
        {
            var value = Map(type.WithNullableAnnotation(NullableAnnotation.NotAnnotated), use);
            return value is null ? null : new Mapping($"{factory}.Optional({value.Codec})", value.Type + " | null", true, value.InputOnly);
        }

        string? primitive = type.SpecialType switch
        {
            SpecialType.System_Boolean => "boolean",
            SpecialType.System_String => "string",
            SpecialType.System_SByte or SpecialType.System_Byte or SpecialType.System_Int16 or SpecialType.System_UInt16
                or SpecialType.System_Int32 or SpecialType.System_UInt32 or SpecialType.System_Int64 or SpecialType.System_UInt64
                or SpecialType.System_Single or SpecialType.System_Double => "number",
            _ => null
        };
        if (type is IArrayTypeSymbol { IsSZArray: true, ElementType.SpecialType: SpecialType.System_Byte }
            || CSharp(type) == "global::System.ReadOnlyMemory<byte>")
            primitive = "Uint8Array";
        if (CSharp(type) == "global::Skathi.NativeBuffer")
            primitive = "import(\"skathi:memory\").NativeBuffer";
        if (CSharp(type) == "global::Skathi.HostFile")
            primitive = "File";
        if (primitive is not null)
            return new Mapping($"{factory}.Scalar<{CSharp(type)}>()", primitive, inputOnly: primitive == "File");

        if (type is IArrayTypeSymbol { IsSZArray: true } array)
        {
            var element = Map(array.ElementType, use);
            if (element is null) return null;
            string itemType = element.Optional ? $"({element.Type})" : element.Type;
            return new Mapping($"{factory}.Array({element.Codec})", itemType + "[]", inputOnly: element.InputOnly);
        }

        if (type is INamedTypeSymbol
            {
                TypeKind: TypeKind.Class or TypeKind.Struct, IsGenericType: false,
                IsAbstract: false, IsRefLikeType: false, SpecialType: SpecialType.None, IsFileLocal: false
            } record
            && record.ContainingAssembly.Name != "Skathi.Hosting"
            && record.BaseType?.SpecialType is SpecialType.System_Object or SpecialType.System_ValueType
            && !CSharp(record).StartsWith("global::System.", StringComparison.Ordinal))
            return Record(record, use);

        Error(Unsupported, use, $"'{type}' has no native mapping. Use a scalar, byte buffer, one-dimensional array or record.");
        return null;
    }

    private Mapping? Record(INamedTypeSymbol record, ISymbol use)
    {
        string alias = record.Name;
        if (!Identifier(alias) || !aliases.Add(alias))
        {
            Error(InvalidRecord, use, $"'{alias}' cannot be used as a unique TypeScript type. Rename the record.");
            return null;
        }
        var members = record.GetMembers().Where(member => !member.IsStatic && member.DeclaredAccessibility == Accessibility.Public).ToList();
        var properties = members.OfType<IPropertySymbol>().ToList();
        if (members.Any(member => member is IFieldSymbol) || properties.Count == 0
            || properties.Any(p => p.IsIndexer || p.GetMethod?.DeclaredAccessibility != Accessibility.Public))
        {
            Error(InvalidRecord, use, $"Use public readable properties on '{alias}' instead of fields or indexers.");
            return null;
        }

        var constructors = record.InstanceConstructors.Where(ctor => ctor.DeclaredAccessibility == Accessibility.Public
            && ctor.Parameters.All(p => p.RefKind == RefKind.None && properties.Count(property => Matches(p, property)) == 1)
            && (ctor.GetAttributes().Any(attr => attr.AttributeClass?.ToDisplayString() == "System.Diagnostics.CodeAnalysis.SetsRequiredMembersAttribute")
                || !properties.Any(property => property.IsRequired && ctor.Parameters.Any(p => Matches(p, property))))
            && properties.All(property => property.SetMethod?.DeclaredAccessibility == Accessibility.Public
                || ctor.Parameters.Any(p => Matches(p, property))))
            .OrderByDescending(ctor => ctor.Parameters.Length).ToList();
        if (constructors.Count == 0 || constructors.Count > 1 && constructors[0].Parameters.Length == constructors[1].Parameters.Length)
        {
            Error(InvalidRecord, use, $"Give '{alias}' one public constructor matching its properties, or a default constructor and public init accessors.");
            return null;
        }

        var keys = new HashSet<string>(StringComparer.Ordinal);
        var reads = new Dictionary<string, string>(StringComparer.Ordinal);
        var fields = new StringBuilder();
        bool inputOnly = false;
        var definition = new StringBuilder($"  export type {alias} = {{\n");
        foreach (var property in properties)
        {
            var rename = Attribute(property, "SkathiNameAttribute");
            string key = rename is null ? Camel(property.Name) : Name(rename) ?? "";
            if (string.IsNullOrWhiteSpace(key) || key.Any(char.IsControl))
            {
                Error(InvalidName, property, "Use a non-empty property name without control characters.", rename);
                return null;
            }
            if (!keys.Add(key))
            {
                Error(Duplicate, property, $"'{key}' is used twice. Give each property a distinct SkathiName.", rename);
                return null;
            }
            var value = Map(property.Type, property);
            if (value is null) return null;
            inputOnly |= value.InputOnly;
            string literal = Quote(key);
            reads.Add(property.Name, $"fields.Get({literal}, {value.Codec})");
            fields.Append("\n            .Field(").Append(literal).Append(", static item => item.")
                .Append(Escape(property.Name)).Append(", ").Append(value.Codec).Append(')');
            definition.Append("    ").Append(Identifier(key) ? key : literal).Append(": ").Append(value.Type).Append(";\n");
        }
        records.Append(definition).Append("  };\n");

        var parameters = constructors[0].Parameters;
        var args = parameters.Select(p => reads[properties.First(property => Matches(p, property)).Name]);
        string name = CSharp(record);
        string create = $"new {name}({string.Join(", ", args)})";
        var setters = properties.Where(property => !parameters.Any(p => Matches(p, property)))
            .Select(property => $"{Escape(property.Name)} = {reads[property.Name]}").ToList();
        if (setters.Count != 0) create += " { " + string.Join(", ", setters) + " }";
        return new Mapping($"module.Record<{name}>(fields => {create}){fields}\n            .Codec", alias, inputOnly: inputOnly);
    }

    private static bool Matches(IParameterSymbol parameter, IPropertySymbol property) =>
        string.Equals(parameter.Name, property.Name, StringComparison.OrdinalIgnoreCase)
        && SymbolEqualityComparer.IncludeNullability.Equals(parameter.Type, property.Type);
}
