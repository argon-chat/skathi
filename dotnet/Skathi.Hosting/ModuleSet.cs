using System.Collections.Concurrent;
using System.Runtime.CompilerServices;
using Microsoft.Extensions.DependencyInjection;

namespace Skathi;

internal sealed class ModuleSet : IDisposable
{
    // Native registrations can outlive an unclean shutdown. A retired ID cannot reach another host.
    private static readonly ConcurrentDictionary<nint, Export> Active = new();
    private static long nextId;
    internal readonly Dictionary<string, SkathiModuleBuilder> Modules = new(StringComparer.Ordinal);

    /// <exception cref="SkathiException">A native module failed to configure.</exception>
    internal ModuleSet(List<SkathiBuilder.ModuleSetup> registrations, IServiceProvider services)
    {
        foreach (var registration in registrations)
        {
            var module = new SkathiModuleBuilder(registration.Name, services);
            Modules.Add(module.Name, module);
            try
            {
                registration.Configure(module, services);
            }
            catch (Exception error)
            {
                Dispose();
                throw new SkathiException(SkathiStatus.StartError, $"Cannot configure native:{module.Name}. {error.Message}", error);
            }
            finally
            {
                module.Seal();
            }
        }
        foreach (var module in Modules.Values)
            foreach (var export in module.Exports)
            {
                export.Id = (nint)Interlocked.Increment(ref nextId);
                Active[export.Id] = export;
            }
    }

    /// <exception cref="InvalidOperationException">The native registration has been detached.</exception>
    internal static Export Find(nint id) => Active.TryGetValue(id, out var export)
        ? export : throw new InvalidOperationException("The native module has detached.");

    public void Dispose()
    {
        foreach (var module in Modules.Values)
        {
            foreach (var export in module.Exports)
            {
                if (export.Id != 0 && Active.TryRemove(export.Id, out var removed))
                    removed.CancelAll();
            }
            module.Exports.Clear();
        }
    }
}

internal readonly record struct Signature(uint Arity, bool Scoped, bool Cancellable);

/// <summary>Arguments borrowed by a generated handler until it returns a value or task.</summary>
public unsafe ref struct SkathiCall
{
    private readonly SkathiModuleBuilder module;
    private readonly Engine.Call input;
    private readonly IServiceProvider? services;
    private readonly CancellationToken cancellation;
    private nuint index;

    internal SkathiCall(SkathiModuleBuilder module, Engine.Call input, IServiceProvider? services, CancellationToken cancellation)
    {
        this.module = module;
        this.input = input;
        this.services = services;
        this.cancellation = cancellation;
    }

    /// <summary>The calling page or isolate.</summary>
    /// <exception cref="OverflowException">The isolate name exceeds the maximum span length.</exception>
    public readonly SkathiCaller Caller => input.Caller == 0 ? default : new(input.IsolateId, input.IsolateName.Decode());

    /// <summary>The service provider for this call.</summary>
    /// <exception cref="InvalidOperationException">The handler did not request a scope.</exception>
    public readonly IServiceProvider Services => services ?? throw new InvalidOperationException("Request a scoped handler to access services.");

    /// <summary>Cancelled on page reload, isolate exit or shutdown for cancellable tasks.</summary>
    public readonly CancellationToken CancellationToken => cancellation;

    /// <summary>Decodes the next JavaScript argument.</summary>
    /// <exception cref="ArgumentNullException">The codec is null.</exception>
    /// <exception cref="ArgumentException">The argument is missing or has the wrong type.</exception>
    /// <exception cref="OverflowException">The value exceeds the target type's range.</exception>
    public T Next<T>(SkathiCodec<T> codec)
    {
        ArgumentNullException.ThrowIfNull(codec);
        return codec.Read(index < input.Count ? input.Args[index++] : default);
    }

    /// <exception cref="ArgumentException">The supplied argument does not match the declared type.</exception>
    /// <exception cref="OverflowException">An argument exceeds the target type's range.</exception>
    /// <exception cref="NotSupportedException">The module has no reader for a requested type.</exception>
    internal T Next<T>()
    {
        if (typeof(T) == typeof(CancellationToken))
        {
            var token = cancellation;
            return Unsafe.As<CancellationToken, T>(ref token);
        }
        if (typeof(T) == typeof(IServiceProvider))
        {
            var provider = Services;
            return Unsafe.As<IServiceProvider, T>(ref provider);
        }
        if (typeof(T) == typeof(SkathiCaller))
        {
            var caller = Caller;
            return Unsafe.As<SkathiCaller, T>(ref caller);
        }
        return Next(module.Codec<T>());
    }
}

/// <summary>Invokes a generated native export with its statically known argument mappings.</summary>
public delegate T SkathiHandler<out T>(SkathiCall call);

internal abstract class Export(SkathiModuleBuilder module, string name, Signature signature)
{
    internal nint Id { get; set; }
    internal string Name => name;
    internal uint Arity => signature.Arity;
    protected bool Cancellable => signature.Cancellable;
    protected bool Scoped => signature.Scoped;
    internal abstract bool IsTask { get; }
    internal abstract void Invoke(Engine.Call input, nint reply, ulong id);
    internal virtual void Cancel(ulong id) { }
    internal virtual void CancelAll() { }

    protected SkathiCall Arguments(Engine.Call input, IServiceScope? scope, CancellationToken token) =>
        new(module, input, scope?.ServiceProvider, token);

    protected IServiceScope? OpenScope() => signature.Scoped ? module.Services.CreateScope() : null;
}

internal sealed class FunctionExport<T>(SkathiModuleBuilder module, string name, Signature signature,
    SkathiHandler<T> invoke, SkathiCodec<T> codec) : Export(module, name, signature)
{
    internal override bool IsTask => false;

    internal override void Invoke(Engine.Call input, nint reply, ulong id)
    {
        T result;
        using (var scope = OpenScope())
            result = invoke(Arguments(input, scope, default));
        Engine.Return(reply, codec, result);
    }
}

internal sealed class TaskExport<T>(SkathiModuleBuilder module, string name, Signature signature,
    SkathiHandler<ValueTask<T>> invoke, SkathiCodec<T> codec) : Export(module, name, signature)
{
    private readonly ModuleTasks tasks = new();
    internal override bool IsTask => true;
    internal override void Cancel(ulong id) => tasks.Cancel(id);
    internal override void CancelAll() => tasks.CancelAll();

    internal override void Invoke(Engine.Call input, nint reply, ulong id)
    {
        var request = Cancellable || Scoped ? tasks.Begin(id, Cancellable) : null;
        IServiceScope? scope = null;
        ValueTask<T> task;
        try
        {
            scope = OpenScope();
            task = invoke(Arguments(input, scope, request?.Source?.Token ?? default));
            if (request is null && task.IsCompletedSuccessfully)
            {
                Engine.Resolve(id, codec, task.Result);
                return;
            }
        }
        catch (Exception error)
        {
            if (request is null)
            {
                Engine.Reject(id, error);
                return;
            }
            task = ValueTask.FromException<T>(error);
        }
        request ??= tasks.Begin(id, false);
        request.Completion = CompleteAsync(task, id, scope, codec, tasks, request);
    }

    private static async Task CompleteAsync(ValueTask<T> task, ulong id, IServiceScope? scope,
        SkathiCodec<T> codec, ModuleTasks tasks, ModuleTasks.Request request)
    {
        try
        {
            T result;
            try
            {
                result = await task.ConfigureAwait(false);
            }
            finally
            {
                if (scope is IAsyncDisposable asyncScope)
                    await asyncScope.DisposeAsync().ConfigureAwait(false);
                else
                    scope?.Dispose();
            }
            Engine.Resolve(id, codec, result);
        }
        catch (Exception error)
        {
            Engine.Reject(id, error);
        }
        finally
        {
            await tasks.EndAsync(id, request).ConfigureAwait(false);
        }
    }
}

internal sealed class ModuleTasks
{
    internal sealed class Request(bool cancellable)
    {
        internal readonly CancellationTokenSource? Source = cancellable ? new() : null;
        internal Task? Completion;
        internal Task? Callbacks;

        internal void Cancel() => Callbacks ??= Source?.CancelAsync();
    }

    private readonly Lock gate = new();
    private readonly Dictionary<ulong, Request> pending = new();
    private bool closed;

    /// <exception cref="OperationCanceledException">The native module has detached.</exception>
    internal Request Begin(ulong id, bool cancellable)
    {
        lock (gate)
        {
            if (closed) throw new OperationCanceledException();
            var request = new Request(cancellable);
            pending.Add(id, request);
            return request;
        }
    }

    internal void Cancel(ulong id)
    {
        lock (gate)
            if (pending.Remove(id, out var request))
                request.Cancel();
    }

    internal void CancelAll()
    {
        lock (gate)
        {
            closed = true;
            foreach (var request in pending.Values)
                request.Cancel();
            pending.Clear();
        }
    }

    internal async ValueTask EndAsync(ulong id, Request request)
    {
        lock (gate)
            pending.Remove(id);

        using (request.Source)
        {
            if (request.Callbacks is not { } callbacks) return;
            try { await callbacks.ConfigureAwait(false); }
            catch (Exception) { /* The owning page has already detached. */ }
        }
    }
}
