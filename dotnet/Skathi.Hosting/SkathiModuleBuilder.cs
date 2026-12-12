using System.Runtime.CompilerServices;
using static Skathi.Engine;

namespace Skathi;

/// <summary>Identifies the page or isolate that invoked a native handler.</summary>
/// <param name="IsolateId">The calling isolate's ID, or zero for the app.</param>
/// <param name="IsolateName">The isolate name, or null for the app.</param>
public readonly record struct SkathiCaller(ulong IsolateId, string? IsolateName)
{
    /// <summary>Whether the application page made the call.</summary>
    public bool IsApp => IsolateName is null;
}

/// <summary>SkathiCaller, IServiceProvider and task cancellation tokens are injected without consuming JS arguments.</summary>
/// <remarks>The service scope lasts until the handler finishes. Task tokens are cancelled on reload, isolate exit and shutdown.</remarks>
public sealed class SkathiModuleBuilder
{
    private Dictionary<Type, SkathiCodec>? records;
    private bool configured;

    internal SkathiModuleBuilder(string name, IServiceProvider services)
    {
        Name = name;
        Services = services;
    }

    internal string Name { get; }
    internal IServiceProvider Services { get; }
    internal List<Export> Exports { get; } = new();
    internal Dictionary<string, SkathiCodec> Events { get; } = new(StringComparer.Ordinal);
    internal int TaskCount { get; private set; }

    internal void Seal() => configured = true;

    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    internal void EnsureConfiguring()
    {
        if (configured) throw new InvalidOperationException("Configure native exports inside the module callback.");
    }

    /// <exception cref="ArgumentNullException">The name is null.</exception>
    /// <exception cref="ArgumentException">The name is blank or contains a NUL.</exception>
    internal static void CheckName(string name)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(name);
        if (name.Contains('\0')) throw new ArgumentException("Remove the NUL from the name.", nameof(name));
    }

    /// <exception cref="NotSupportedException">The type has no registered mapping.</exception>
    internal SkathiCodec<T> Codec<T>() => ModuleValues.Scalar<T>()
        ?? records?.GetValueOrDefault(typeof(T)) as SkathiCodec<T> ?? throw Unsupported(typeof(T));

    private NotSupportedException Unsupported(Type type) =>
        new($"Register a record mapping for {type.Name} before using it in native:{Name}.");

    /// <summary>Registers a record reader. Chain Field calls to declare the properties returned to JS.</summary>
    /// <exception cref="ArgumentNullException">The reader is null.</exception>
    /// <exception cref="ArgumentException">The type is injected by the host or already has a mapping.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    public SkathiRecordBuilder<T> Record<T>(Func<SkathiFields, T> read)
    {
        EnsureConfiguring();
        ArgumentNullException.ThrowIfNull(read);
        records ??= new();
        if (typeof(T) == typeof(SkathiCaller) || typeof(T) == typeof(IServiceProvider) || typeof(T) == typeof(CancellationToken))
            throw new ArgumentException($"The host supplies {typeof(T).Name} to handlers.", nameof(read));
        if (ModuleValues.Supports(typeof(T)) || records.ContainsKey(typeof(T)))
            throw new ArgumentException($"A mapping for {typeof(T).Name} already exists.", nameof(read));

        var record = new SkathiRecordBuilder<T>(this);
        records.Add(typeof(T), new SkathiCodec<T>(Kind.Record,
            value => read(new SkathiFields(this, value.Properties)), record.Write));
        return record;
    }

    /// <summary>Declares an event that ISkathiHandle.EmitTo can send to subscribers.</summary>
    /// <exception cref="ArgumentNullException">The name is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">The event type has no registered mapping.</exception>
    public void Event<T>(string name) => AddEvent<T>(name, null);

    /// <summary>Declares an event with an explicit payload mapping.</summary>
    /// <exception cref="ArgumentNullException">The name or mapping is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    public void Event<T>(string name, SkathiCodec<T> codec)
    {
        ArgumentNullException.ThrowIfNull(codec);
        AddEvent(name, codec);
    }

    private void AddEvent<T>(string name, SkathiCodec<T>? codec)
    {
        EnsureConfiguring();
        CheckName(name);
        if (!Events.TryAdd(name, codec ?? Codec<T>()))
            throw new ArgumentException($"Event '{name}' is already declared on native:{Name}.", nameof(name));
    }

    private void ValidateExport(string name, Delegate handler)
    {
        EnsureConfiguring();
        ArgumentNullException.ThrowIfNull(handler);
        CheckName(name);
        foreach (var export in Exports)
            if (export.Name == name)
                throw new ArgumentException($"Export '{name}' is already declared on native:{Name}.", nameof(name));
    }

    /// <summary>Registers a generated function. Arity counts only JavaScript arguments.</summary>
    /// <exception cref="ArgumentNullException">The name, handler or mapping is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    public void Function<T>(string name, uint arity, SkathiHandler<T> handler, SkathiCodec<T> result, bool scoped = false)
    {
        ValidateExport(name, handler);
        ArgumentNullException.ThrowIfNull(result);
        Exports.Add(new FunctionExport<T>(this, name, new Signature(arity, scoped, false), handler, result));
    }

    /// <summary>Registers a generated task. Arity counts only JavaScript arguments.</summary>
    /// <exception cref="ArgumentNullException">The name, handler or mapping is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    public void Task<T>(string name, uint arity, SkathiHandler<ValueTask<T>> handler, SkathiCodec<T> result,
        bool scoped = false, bool cancellable = false)
    {
        ValidateExport(name, handler);
        ArgumentNullException.ThrowIfNull(result);
        Exports.Add(new TaskExport<T>(this, name, new Signature(arity, scoped, cancellable), handler, result));
        TaskCount++;
    }

    private Signature Validate(string name, Delegate handler, bool task, ReadOnlySpan<Type> parameters)
    {
        ValidateExport(name, handler);
        uint arity = 0;
        bool scoped = false, cancellable = false;
        foreach (var type in parameters)
        {
            if (type == typeof(SkathiCaller)) continue;
            if (type == typeof(IServiceProvider)) scoped = true;
            else if (type == typeof(CancellationToken))
            {
                if (!task) throw new NotSupportedException("Use a task handler to receive a cancellation token.");
                cancellable = true;
            }
            else if (ModuleValues.Supports(type) || records?.ContainsKey(type) == true) arity++;
            else throw Unsupported(type);
        }
        return new Signature(arity, scoped, cancellable);
    }

    private void AddFunction<T>(string name, Delegate handler, SkathiHandler<T> invoke, params ReadOnlySpan<Type> parameters)
    {
        var signature = Validate(name, handler, false, parameters);
        Exports.Add(new FunctionExport<T>(this, name, signature, invoke, Codec<T>()));
    }

    private void AddTask<T>(string name, Delegate handler, SkathiHandler<ValueTask<T>> invoke, params ReadOnlySpan<Type> parameters)
    {
        var signature = Validate(name, handler, true, parameters);
        Exports.Add(new TaskExport<T>(this, name, signature, invoke, Codec<T>()));
        TaskCount++;
    }

    /// <summary>Registers a synchronous function on the Skathi UI thread.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    public void Function<TResult>(string name, Func<TResult> handler) =>
        AddFunction<TResult>(name, handler, call => handler());

    /// <summary>Registers a synchronous function on the Skathi UI thread.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    public void Function<T1, TResult>(string name, Func<T1, TResult> handler) =>
        AddFunction<TResult>(name, handler, call => handler(call.Next<T1>()),
            typeof(T1));

    /// <summary>Registers a synchronous function on the Skathi UI thread.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    public void Function<T1, T2, TResult>(string name, Func<T1, T2, TResult> handler) =>
        AddFunction<TResult>(name, handler, call => handler(call.Next<T1>(), call.Next<T2>()),
            typeof(T1), typeof(T2));

    /// <summary>Registers a synchronous function on the Skathi UI thread.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    public void Function<T1, T2, T3, TResult>(string name, Func<T1, T2, T3, TResult> handler) =>
        AddFunction<TResult>(name, handler, call => handler(call.Next<T1>(), call.Next<T2>(), call.Next<T3>()),
            typeof(T1), typeof(T2), typeof(T3));

    /// <summary>Registers a synchronous function on the Skathi UI thread.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    public void Function<T1, T2, T3, T4, TResult>(string name, Func<T1, T2, T3, T4, TResult> handler) =>
        AddFunction<TResult>(name, handler, call => handler(call.Next<T1>(), call.Next<T2>(), call.Next<T3>(), call.Next<T4>()),
            typeof(T1), typeof(T2), typeof(T3), typeof(T4));

    /// <summary>Starts a Task on the UI thread and returns a JS promise.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    public void Task<TResult>(string name, Func<Task<TResult>> handler) =>
        AddTask<TResult>(name, handler, call => new ValueTask<TResult>(handler()));

    /// <summary>Starts a Task on the UI thread and returns a JS promise.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    public void Task<T1, TResult>(string name, Func<T1, Task<TResult>> handler) =>
        AddTask<TResult>(name, handler, call => new ValueTask<TResult>(handler(call.Next<T1>())),
            typeof(T1));

    /// <summary>Starts a Task on the UI thread and returns a JS promise.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    public void Task<T1, T2, TResult>(string name, Func<T1, T2, Task<TResult>> handler) =>
        AddTask<TResult>(name, handler, call => new ValueTask<TResult>(handler(call.Next<T1>(), call.Next<T2>())),
            typeof(T1), typeof(T2));

    /// <summary>Starts a Task on the UI thread and returns a JS promise.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    public void Task<T1, T2, T3, TResult>(string name, Func<T1, T2, T3, Task<TResult>> handler) =>
        AddTask<TResult>(name, handler, call => new ValueTask<TResult>(handler(call.Next<T1>(), call.Next<T2>(), call.Next<T3>())),
            typeof(T1), typeof(T2), typeof(T3));

    /// <summary>Starts a Task on the UI thread and returns a JS promise.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    public void Task<T1, T2, T3, T4, TResult>(string name, Func<T1, T2, T3, T4, Task<TResult>> handler) =>
        AddTask<TResult>(name, handler, call => new ValueTask<TResult>(handler(call.Next<T1>(), call.Next<T2>(), call.Next<T3>(), call.Next<T4>())),
            typeof(T1), typeof(T2), typeof(T3), typeof(T4));

    /// <summary>Starts a ValueTask on the UI thread and returns a JS promise.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    [OverloadResolutionPriority(1)]
    public void Task<TResult>(string name, Func<ValueTask<TResult>> handler) =>
        AddTask<TResult>(name, handler, call => handler());

    /// <summary>Starts a ValueTask on the UI thread and returns a JS promise.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    [OverloadResolutionPriority(1)]
    public void Task<T1, TResult>(string name, Func<T1, ValueTask<TResult>> handler) =>
        AddTask<TResult>(name, handler, call => handler(call.Next<T1>()),
            typeof(T1));

    /// <summary>Starts a ValueTask on the UI thread and returns a JS promise.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    [OverloadResolutionPriority(1)]
    public void Task<T1, T2, TResult>(string name, Func<T1, T2, ValueTask<TResult>> handler) =>
        AddTask<TResult>(name, handler, call => handler(call.Next<T1>(), call.Next<T2>()),
            typeof(T1), typeof(T2));

    /// <summary>Starts a ValueTask on the UI thread and returns a JS promise.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    [OverloadResolutionPriority(1)]
    public void Task<T1, T2, T3, TResult>(string name, Func<T1, T2, T3, ValueTask<TResult>> handler) =>
        AddTask<TResult>(name, handler, call => handler(call.Next<T1>(), call.Next<T2>(), call.Next<T3>()),
            typeof(T1), typeof(T2), typeof(T3));

    /// <summary>Starts a ValueTask on the UI thread and returns a JS promise.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentException">The name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A parameter or result type has no registered mapping.</exception>
    [OverloadResolutionPriority(1)]
    public void Task<T1, T2, T3, T4, TResult>(string name, Func<T1, T2, T3, T4, ValueTask<TResult>> handler) =>
        AddTask<TResult>(name, handler, call => handler(call.Next<T1>(), call.Next<T2>(), call.Next<T3>(), call.Next<T4>()),
            typeof(T1), typeof(T2), typeof(T3), typeof(T4));
}
