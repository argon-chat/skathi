using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Microsoft.Extensions.DependencyInjection;

namespace Skathi;

internal sealed unsafe partial class Engine
{
    [ThreadStatic]
    internal static nint CurrentContext;
    internal IServiceProvider Services { get; private set; } = null!;
    internal SkathiDispatcher Dispatcher { get; private set; } = null!;
    internal string? StorageDirectory { get; private set; }
    private SkathiBuilder hooks = null!;
    private ulong currentPage;

    private void RegisterHooks(ref Options options, SkathiBuilder builder, IServiceProvider services)
    {
        hooks = builder;
        Services = services;
        Dispatcher = services.GetRequiredService<SkathiDispatcher>();
        options.Setup = &Setup;
        options.User = GCHandle<Engine>.ToIntPtr(new GCHandle<Engine>(this));
        options.HookUser = options.User;
        options.ReleaseHooks = &ReleaseHooks;
        if (builder.FrameCallback is not null) options.Frame = &Frame;
        options.Reload = &Reload;
        options.Shutdown = &Shutdown;
    }

    private void RunCallback(Context* context, Action<SkathiHostContext> action)
    {
        var previous = CurrentContext;
        CurrentContext = (nint)context;
        try
        {
            action(new SkathiHostContext(this, CurrentContext, context->Generation));
        }
        finally
        {
            CurrentContext = previous;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int Setup(nint user, Context* context)
    {
        var engine = GCHandle<Engine>.FromIntPtr(user).Target!;
        try
        {
            var dir = context->StorageDir.Decode();
            engine.StorageDirectory = dir.Length == 0 ? null : dir;
            Volatile.Write(ref engine.currentPage, context->Generation);
            engine.Dispatcher.Active = engine;
            if (engine.hooks.OnSetup is { } setup) engine.RunCallback(context, setup);
            return 0;
        }
        catch (Exception error)
        {
            engine.Dispatcher.Active = null;
            engine.setupError = error;
            return 1;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Frame(nint user, Context* context)
    {
        var engine = GCHandle<Engine>.FromIntPtr(user).Target!;
        if (engine.setupError is null)
            engine.Notify(context, engine.hooks.FrameCallback);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Reload(nint user, Context* context)
    {
        var engine = GCHandle<Engine>.FromIntPtr(user).Target!;
        Volatile.Write(ref engine.currentPage, context->Generation);
        engine.Notify(context, engine.hooks.ReloadCallback);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Shutdown(nint user, Context* context)
    {
        var engine = GCHandle<Engine>.FromIntPtr(user).Target!;
        engine.Dispatcher.Active = null;
        engine.Notify(context, engine.hooks.ShutdownCallback);
    }

    private void Notify(Context* context, Action<SkathiHostContext>? action)
    {
        if (action is null) return;
        try
        {
            RunCallback(context, action);
        }
        catch (Exception error)
        {
            setupError ??= error;
            try { Services.GetRequiredService<ISkathiHandle>().Close(); }
            catch (Exception closeError) { setupError = new AggregateException(error, closeError); }
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void ReleaseHooks(nint user)
    {
        using var registration = GCHandle<Engine>.FromIntPtr(user);
        var engine = registration.Target!;
        if (engine.Dispatcher.Active == engine) engine.Dispatcher.Active = null;
    }

    internal Task Post(Action<SkathiHostContext> action, CancellationToken token)
    {
        ulong generation = Volatile.Read(ref currentPage);
        var work = new Work(this, action, token);
        var registration = new GCHandle<Work>(work);
        Report report;
        try
        {
            report = DispatchNative(generation, &Dispatch, GCHandle<Work>.ToIntPtr(registration));
        }
        catch
        {
            registration.Dispose();
            work.Cancel();
            throw;
        }
        using (report)
        {
            if (report.Status is not (SkathiStatus.Ok or SkathiStatus.Closed))
                throw new SkathiException(report.Status, report.Message.Decode());
        }
        return work.Task;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Dispatch(nint user, Context* context)
    {
        using var registration = GCHandle<Work>.FromIntPtr(user);
        var work = registration.Target!;
        if (context == null) work.Cancel();
        else work.Execute(context);
    }

    private sealed class Work : TaskCompletionSource
    {
        private readonly Engine engine;
        private readonly CancellationTokenRegistration cancellation;
        private Action<SkathiHostContext>? callback;

        internal Work(Engine engine, Action<SkathiHostContext> action, CancellationToken token)
            : base(TaskCreationOptions.RunContinuationsAsynchronously)
        {
            this.engine = engine;
            callback = action;
            if (token.CanBeCanceled)
                cancellation = token.UnsafeRegister(static (state, token) => ((Work)state!).Skip(token), this);
        }

        private void Skip(CancellationToken token)
        {
            if (Interlocked.Exchange(ref callback, null) is not null) TrySetCanceled(token);
        }

        internal void Cancel()
        {
            cancellation.Unregister();
            Skip(default);
        }

        internal void Execute(Context* context)
        {
            cancellation.Unregister();
            var action = Interlocked.Exchange(ref callback, null);
            if (action is null) return;
            try
            {
                engine.RunCallback(context, action);
                TrySetResult();
            }
            catch (Exception error)
            {
                TrySetException(error);
            }
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Cookie
    {
        public Slice Url, Name, Value, Domain, Path;
        public long Expires;
        public uint Flags;
        public SkathiSameSite SameSite;
    }

    internal static void SetCookie(nint context, string url, string name, string value, string? domain, string? path,
        bool secure, bool httpOnly, SkathiSameSite sameSite, DateTimeOffset? expires)
    {
        byte* storage = stackalloc byte[StackLimit];
        var buffer = new Buffer(storage, StackLimit);
        try
        {
            var cookie = new Cookie
            {
                Url = buffer.Write(url),
                Name = buffer.Write(name),
                Value = buffer.Write(value),
                Domain = buffer.Write(domain),
                Path = buffer.Write(path),
                Expires = expires?.ToUnixTimeSeconds() ?? 0,
                Flags = (secure ? 1u : 0) | (httpOnly ? 2u : 0) | (expires.HasValue ? 4u : 0),
                SameSite = sameSite
            };
            using var report = SetCookieNative(context, &cookie);
            if (report.Status != SkathiStatus.Ok)
                throw new SkathiException(report.Status, report.Message.Decode());
        }
        finally { buffer.Dispose(); }
    }

    internal static string? Secret(nint context, string name, string? value)
    {
        byte* storage = stackalloc byte[StackLimit];
        var buffer = new Buffer(storage, StackLimit);
        try
        {
            using var report = value is null
                ? ReadSecretNative(context, buffer.Write(name))
                : WriteSecretNative(context, buffer.Write(name), buffer.Write(value));
            if (report.Status != SkathiStatus.Ok)
                throw new SkathiException(report.Status, report.Message.Decode());
            return report.Message.IsNull ? null : report.Message.Decode();
        }
        finally { buffer.Dispose(); }
    }

    [LibraryImport(Library, EntryPoint = "skathi_dispatch")]
    private static partial Report DispatchNative(ulong generation, delegate* unmanaged[Cdecl]<nint, Context*, void> callback, nint user);

    [LibraryImport(Library, EntryPoint = "skathi_set_cookie")]
    private static partial Report SetCookieNative(nint context, Cookie* cookie);

    [LibraryImport(Library, EntryPoint = "skathi_read_secret")]
    private static partial Report ReadSecretNative(nint context, Slice name);

    [LibraryImport(Library, EntryPoint = "skathi_write_secret")]
    private static partial Report WriteSecretNative(nint context, Slice name, Slice value);
}
