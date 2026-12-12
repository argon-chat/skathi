using System.Numerics;
using System.Text;
using static Skathi.Engine;

namespace Skathi;

internal delegate Value Encode<in T>(ref Engine.Buffer buffer, T value);

internal sealed class Codec<T>(Kind kind, Func<Value, T> decode, Encode<T> encode)
{
    internal T Read(Value value)
    {
        if (value.Kind is Kind.Null or Kind.Missing && default(T) is null)
            return default!;
        if (value.Kind != kind)
            throw new ArgumentException($"Expected {kind} for {typeof(T).Name}, received {value.Kind}.");
        return decode(value);
    }

    internal Value Write(ref Engine.Buffer buffer, T value) =>
        value is null ? new Value { Kind = Kind.Null } : encode(ref buffer, value);
}

internal static class ModuleValues
{
    private const double MaxInteger = 9007199254740991d;
    private static readonly Dictionary<Type, object> Scalars = new();

    static ModuleValues()
    {
        Integer<sbyte>();
        Integer<byte>();
        Integer<short>();
        Integer<ushort>();
        Integer<int>();
        Integer<uint>();
        Integer<long>();
        Integer<ulong>();
        Add<double>(Kind.Number, static value => value.Number,
            static (ref Engine.Buffer buffer, double value) => Number(value));
        Add<float>(Kind.Number, static value => (float)value.Number,
            static (ref Engine.Buffer buffer, float value) => Number(value));
        Add<bool>(Kind.Boolean, static value => value.Boolean != 0,
            static (ref Engine.Buffer buffer, bool value) => new Value { Kind = Kind.Boolean, Boolean = value ? 1 : 0 });
        Scalars.Add(typeof(string), new Codec<string>(Kind.String, static value => value.Data.Decode(),
            static (ref Engine.Buffer buffer, string value) => new Value { Kind = Kind.String, Data = buffer.Write(value) }));
        Scalars.Add(typeof(byte[]), new Codec<byte[]>(Kind.Bytes, static value => value.Data.Bytes.ToArray(),
            static (ref Engine.Buffer buffer, byte[] value) => new Value { Kind = Kind.Bytes, Data = buffer.Write(value) }));
        Add<ReadOnlyMemory<byte>>(Kind.Bytes, static value => value.Data.Bytes.ToArray(),
            static (ref Engine.Buffer buffer, ReadOnlyMemory<byte> value) =>
                new Value { Kind = Kind.Bytes, Data = buffer.Write(value.Span) });
    }

    private static void Integer<T>() where T : struct, IBinaryInteger<T> =>
        Add<T>(Kind.Number, static value =>
        {
            if (!double.IsInteger(value.Number))
                throw new ArgumentException($"Expected a whole number for {typeof(T).Name}.");
            return T.CreateChecked(value.Number);
        }, static (ref Engine.Buffer buffer, T value) => Number(double.CreateChecked(value)));

    private static Value Number(double value)
    {
        if (!double.IsFinite(value) || Math.Abs(value) > MaxInteger)
            throw new ArgumentOutOfRangeException(nameof(value), "Use a finite number in the JS safe integer range.");
        return new Value { Kind = Kind.Number, Number = value };
    }

    private static void Add<T>(Kind kind, Func<Value, T> read, Encode<T> write) where T : struct
    {
        Scalars.Add(typeof(T), new Codec<T>(kind, read, write));
        Scalars.Add(typeof(T?), new Codec<T?>(kind, value => read(value),
            (ref Engine.Buffer buffer, T? value) => write(ref buffer, value.GetValueOrDefault())));
    }

    internal static bool Supports(Type type) => Scalars.ContainsKey(type);

    private static class BuiltIn<T>
    {
        internal static readonly Codec<T>? Codec = Scalars.GetValueOrDefault(typeof(T)) as Codec<T>;
    }

    internal static Codec<T>? Scalar<T>() => BuiltIn<T>.Codec;
}

/// <summary>Reads fields of a borrowed native record. Only valid while decoding a call.</summary>
public readonly ref struct SkathiFields
{
    private readonly SkathiModuleBuilder module;
    private readonly ReadOnlySpan<Field> fields;

    internal SkathiFields(SkathiModuleBuilder module, ReadOnlySpan<Field> fields)
    {
        this.module = module;
        this.fields = fields;
    }

    /// <summary>Reads a named field. Absent and null fields map to null for reference and nullable types.</summary>
    /// <exception cref="ArgumentNullException">The field name is null.</exception>
    /// <exception cref="ArgumentException">The field has the wrong type or a required value is missing.</exception>
    /// <exception cref="InvalidOperationException">The reader was not provided by a native call.</exception>
    /// <exception cref="OverflowException">The field exceeds the target type's range.</exception>
    /// <exception cref="NotSupportedException">The module has no reader for the requested type.</exception>
    public T Get<T>(string name)
    {
        ArgumentNullException.ThrowIfNull(name);
        if (module is null) throw new InvalidOperationException("Read fields inside a record callback.");
        var codec = module.Codec<T>();
        int size = Encoding.UTF8.GetByteCount(name);
        Span<byte> key = size <= 256 ? stackalloc byte[size] : default;
        if (!key.IsEmpty) Encoding.UTF8.GetBytes(name, key);
        foreach (ref readonly var field in fields)
            if (field.Key.Bytes.Length == size && (size <= 256 ? field.Key.Bytes.SequenceEqual(key) : field.Key.Decode() == name))
                return codec.Read(field.Value);
        return codec.Read(default);
    }
}

/// <summary>Maps a managed record to named JS properties without reflection.</summary>
public sealed class SkathiRecordBuilder<T>
{
    private readonly SkathiModuleBuilder module;
    private readonly List<Property> properties = new();
    private readonly record struct Property(string Name, Encode<T> Write);

    internal SkathiRecordBuilder(SkathiModuleBuilder module) => this.module = module;

    /// <summary>Adds a property to the record sent to JS.</summary>
    /// <exception cref="ArgumentNullException">The name or getter is null.</exception>
    /// <exception cref="ArgumentException">The property has already been registered.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">The field type has no registered mapping.</exception>
    public SkathiRecordBuilder<T> Field<TField>(string name, Func<T, TField> get)
    {
        module.EnsureConfiguring();
        ArgumentNullException.ThrowIfNull(name);
        ArgumentNullException.ThrowIfNull(get);
        foreach (var property in properties)
            if (property.Name == name)
                throw new ArgumentException($"The property '{name}' is already registered.", nameof(name));
        var codec = module.Codec<TField>();
        properties.Add(new Property(name, (ref Engine.Buffer buffer, T value) => codec.Write(ref buffer, get(value))));
        return this;
    }

    internal unsafe Value Write(ref Engine.Buffer buffer, T value)
    {
        if (buffer.Depth >= 126)
            throw new ArgumentException("Reduce record nesting or remove cycles from the value.", nameof(value));
        buffer.Depth++;
        Field* fields = buffer.Allocate<Field>(properties.Count);
        for (int i = 0; i < properties.Count; i++)
        {
            var property = properties[i];
            fields[i] = new Field { Key = buffer.Write(property.Name), Value = property.Write(ref buffer, value) };
        }
        buffer.Depth--;
        return new Value { Kind = Kind.Record, Fields = fields, Length = (nuint)properties.Count };
    }
}
