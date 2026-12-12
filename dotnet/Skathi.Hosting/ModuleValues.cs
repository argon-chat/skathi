using System.Numerics;
using System.Text;
using static Skathi.Engine;

namespace Skathi;

internal delegate Value Encode<in T>(ref Engine.Buffer buffer, T value);

/// <summary>Composes mappings for generated signatures. Each use retains its own nullability.</summary>
public abstract class SkathiCodec
{
    internal SkathiCodec(Kind kind, Type type) => (Kind, Type) = (kind, type);
    internal Kind Kind { get; }
    internal Type Type { get; }

    /// <summary>Gets the non-null mapping for a scalar or binary value.</summary>
    /// <exception cref="NotSupportedException">The type is not a built-in value.</exception>
    public static SkathiCodec<T> Scalar<T>() where T : notnull => ModuleValues.BuiltIn<T>.Required
        ?? throw new NotSupportedException($"Use a record or array mapping for {typeof(T).Name}.");

    /// <summary>Maps a nullable reference, leaving its nested fields unchanged.</summary>
    /// <exception cref="ArgumentNullException">The mapping is null.</exception>
    public static SkathiCodec<T?> Optional<T>(SkathiCodec<T> codec) where T : class
    {
        ArgumentNullException.ThrowIfNull(codec);
        return new(codec.Kind, value => codec.Read(value),
            (ref Engine.Buffer buffer, T? value) => codec.Write(ref buffer, value!));
    }

    /// <summary>Maps a nullable value type.</summary>
    /// <exception cref="ArgumentNullException">The mapping is null.</exception>
    public static SkathiCodec<T?> Nullable<T>(SkathiCodec<T> codec) where T : struct
    {
        ArgumentNullException.ThrowIfNull(codec);
        return new(codec.Kind, value => codec.Read(value),
            (ref Engine.Buffer buffer, T? value) => codec.Write(ref buffer, value.GetValueOrDefault()));
    }

    /// <summary>Maps a JavaScript array. Use the binary scalar for Uint8Array.</summary>
    /// <exception cref="ArgumentNullException">The element mapping is null.</exception>
    public static unsafe SkathiCodec<T[]> Array<T>(SkathiCodec<T> element)
    {
        ArgumentNullException.ThrowIfNull(element);
        return new(Kind.Array, value =>
        {
            if (value.Length == 0) return System.Array.Empty<T>();
            var items = new T[checked((int)value.Length)];
            for (int i = 0; i < items.Length; i++)
                items[i] = element.Read(value.Items[i]);
            return items;
        }, (ref Engine.Buffer buffer, T[] items) =>
        {
            buffer.EnterContainer();
            var values = buffer.Allocate<Value>(items.Length);
            for (int i = 0; i < items.Length; i++)
                values[i] = element.Write(ref buffer, items[i]);
            buffer.Depth--;
            return new Value { Kind = Kind.Array, Items = values, Length = (nuint)items.Length };
        }, false);
    }

    /// <summary>Maps a handler without a result to JavaScript undefined.</summary>
    public static SkathiCodec<ValueTuple> Void { get; } = new(Kind.Missing, static value => default,
        static (ref Engine.Buffer buffer, ValueTuple value) => default);
}

/// <summary>A typed mapping between JavaScript and a managed value.</summary>
public sealed class SkathiCodec<T> : SkathiCodec
{
    private readonly Func<Value, T> decode;
    private readonly Encode<T> encode;
    private readonly bool allowsNull;

    internal SkathiCodec(Kind kind, Func<Value, T> decode, Encode<T> encode, bool nullable = true) : base(kind, typeof(T))
    {
        this.decode = decode;
        this.encode = encode;
        allowsNull = nullable && default(T) is null;
    }

    internal SkathiCodec<T> Required() => allowsNull ? new(Kind, decode, encode, false) : this;

    internal T Read(Value value)
    {
        if (value.Kind is Kind.Null or Kind.Missing && allowsNull)
            return default!;
        if (value.Kind != Kind)
            throw new ArgumentException($"Expected {Kind} for {typeof(T).Name}, received {value.Kind}.");
        return decode(value);
    }

    internal Value Write(ref Engine.Buffer buffer, T value)
    {
        if (value is not null) return encode(ref buffer, value);
        if (!allowsNull) throw new ArgumentException($"Expected a non-null {typeof(T).Name}.", nameof(value));
        return new Value { Kind = Kind.Null };
    }
}

internal static class ModuleValues
{
    private const double MaxInteger = 9007199254740991d;
    private static readonly Dictionary<Type, SkathiCodec> Scalars = new();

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
        Scalars.Add(typeof(string), new SkathiCodec<string>(Kind.String, static value => value.Data.Decode(),
            static (ref Engine.Buffer buffer, string value) => new Value { Kind = Kind.String, Data = buffer.Write(value) }));
        Scalars.Add(typeof(byte[]), new SkathiCodec<byte[]>(Kind.Bytes, static value => value.Data.Bytes.ToArray(),
            static (ref Engine.Buffer buffer, byte[] value) => new Value { Kind = Kind.Bytes, Data = buffer.Write(value) }));
        Add<ReadOnlyMemory<byte>>(Kind.Bytes, static value => value.Data.Bytes.ToArray(),
            static (ref Engine.Buffer buffer, ReadOnlyMemory<byte> value) =>
                new Value { Kind = Kind.Bytes, Data = buffer.Write(value.Span) });
        Scalars.Add(typeof(NativeBuffer), new SkathiCodec<NativeBuffer>(Kind.NativeBuffer,
            static value => new NativeBuffer(value.BufferId),
            static (ref Engine.Buffer buffer, NativeBuffer value) => buffer.Move(value)));
        Scalars.Add(typeof(HostFile), new SkathiCodec<HostFile>(Kind.HostFile,
            static value => new HostFile(value.Data.Decode()),
            static (ref Engine.Buffer buffer, HostFile value) =>
                throw new NotSupportedException("A disk-backed File is only available as a native module argument.")));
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
        Scalars.Add(typeof(T), new SkathiCodec<T>(kind, read, write));
        Scalars.Add(typeof(T?), new SkathiCodec<T?>(kind, value => read(value),
            (ref Engine.Buffer buffer, T? value) => write(ref buffer, value.GetValueOrDefault())));
    }

    internal static bool Supports(Type type) => Scalars.ContainsKey(type);

    internal static class BuiltIn<T>
    {
        internal static readonly SkathiCodec<T>? Codec = Scalars.GetValueOrDefault(typeof(T)) as SkathiCodec<T>;
        internal static readonly SkathiCodec<T>? Required = Codec?.Required();
    }

    internal static SkathiCodec<T>? Scalar<T>() => BuiltIn<T>.Codec;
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
        return Get(name, module.Codec<T>());
    }

    /// <summary>Reads a named field using its declared mapping.</summary>
    /// <exception cref="ArgumentNullException">The name or mapping is null.</exception>
    /// <exception cref="ArgumentException">The field has the wrong type or a required value is missing.</exception>
    /// <exception cref="InvalidOperationException">The reader was not provided by a native call.</exception>
    /// <exception cref="OverflowException">The field exceeds the target type's range.</exception>
    public T Get<T>(string name, SkathiCodec<T> codec)
    {
        ArgumentNullException.ThrowIfNull(name);
        ArgumentNullException.ThrowIfNull(codec);
        if (module is null) throw new InvalidOperationException("Read fields inside a record callback.");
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

    /// <summary>The non-null mapping for this record.</summary>
    public SkathiCodec<T> Codec => module.Codec<T>().Required();

    /// <summary>Adds a property to the record sent to JS.</summary>
    /// <exception cref="ArgumentNullException">The name or getter is null.</exception>
    /// <exception cref="ArgumentException">The property has already been registered.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">The field type has no registered mapping.</exception>
    public SkathiRecordBuilder<T> Field<TField>(string name, Func<T, TField> get) =>
        Add(name, get, null);

    /// <summary>Adds a property using its declared mapping.</summary>
    /// <exception cref="ArgumentNullException">The name, getter or mapping is null.</exception>
    /// <exception cref="ArgumentException">The property has already been registered.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    public SkathiRecordBuilder<T> Field<TField>(string name, Func<T, TField> get, SkathiCodec<TField> codec)
    {
        ArgumentNullException.ThrowIfNull(codec);
        return Add(name, get, codec);
    }

    private SkathiRecordBuilder<T> Add<TField>(string name, Func<T, TField> get, SkathiCodec<TField>? codec)
    {
        module.EnsureConfiguring();
        ArgumentNullException.ThrowIfNull(name);
        ArgumentNullException.ThrowIfNull(get);
        foreach (var property in properties)
            if (property.Name == name)
                throw new ArgumentException($"The property '{name}' is already registered.", nameof(name));
        codec ??= module.Codec<TField>();
        properties.Add(new Property(name, (ref Engine.Buffer buffer, T value) => codec.Write(ref buffer, get(value))));
        return this;
    }

    internal unsafe Value Write(ref Engine.Buffer buffer, T value)
    {
        buffer.EnterContainer();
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
