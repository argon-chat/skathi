using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Skathi;

internal static class ManagedModules
{
    internal static async Task RunAsync(string payload)
    {
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(25));
        await RejectAsync(payload, SkathiStatus.StartError, static module =>
        {
            module.Function("duplicate", static () => 1);
            module.Task("duplicate", static () => Task.FromResult(2));
        }, deadline.Token);
        await RejectAsync(payload, SkathiStatus.InvalidArgument,
            static module => module.Function("then", static () => 1), deadline.Token);

        var builder = SkathiApplication.CreateBuilder();
        builder.Services.AddSingleton<Probe>();
        builder.Services.AddScoped<Lease>();
        builder.Services.AddHostedService<Updates>();
        builder.Skathi.Visible(false).Activate(false).PayloadFile(payload).Module("users", Configure);

        await using var app = builder.Build();
        var probe = app.Services.GetRequiredService<Probe>();
        var ui = app.Skathi;
        Check(!ui.EmitTo("users", "done", 0), "event before boot");
        await app.StartAsync(deadline.Token);
        await app.WaitForShutdownAsync(deadline.Token);
        var exit = await ui.Completion;
        Check(exit is { Clean: true, ExitCode: 42 }, exit.Summary);
        await probe.AppCancelled.Task.WaitAsync(deadline.Token);
        Check(probe.Created >= 4 && probe.Created == probe.Disposed, "per-call scope disposal");
        Check(!ui.EmitTo("users", "done", 0), "event after shutdown");
        try
        {
            probe.Registration!.Event<int>("late");
            throw new Exception("late registration was accepted");
        }
        catch (InvalidOperationException) { }

        Collect();
        Check(!probe.Count!.IsAlive && !probe.Get!.IsAlive, "callbacks survived native detachment");
        GC.KeepAlive(builder);
        GC.KeepAlive(probe.Registration);
    }

    private static async Task RejectAsync(string payload, SkathiStatus expected, Action<SkathiModuleBuilder> configure,
        CancellationToken token)
    {
        var builder = SkathiApplication.CreateBuilder();
        builder.Skathi.PayloadFile(payload).Visible(false).Module("rejected", configure);
        await using var app = builder.Build();
        try
        {
            await app.StartAsync(token);
            throw new Exception("invalid module started");
        }
        catch (SkathiException error) when (error.Status == expected)
        {
            Check(app.Skathi.Completion.Exception?.InnerException == error, "inconsistent registration failure");
        }
    }

    private static void Configure(SkathiModuleBuilder module, IServiceProvider services)
    {
        var probe = services.GetRequiredService<Probe>();
        probe.Registration = module;
        var users = new Users(probe);
        Func<int> count = users.Count;
        Func<int, CancellationToken, Task<User>> get = users.GetAsync;
        probe.Count = new WeakReference(count);
        probe.Get = new WeakReference(get);

        module.Record<User>(static fields => new User(fields.Get<int>("id"), fields.Get<string>("name"),
                fields.Get<ReadOnlyMemory<byte>>("bytes")))
            .Field("id", static user => user.Id)
            .Field("name", static user => user.Name)
            .Field("bytes", static user => user.Bytes);
        module.Function("count", count);
        module.Function("caller", static (SkathiCaller caller) => caller.IsolateName ?? "page");
        module.Function("callerId", static (SkathiCaller caller) => caller.IsolateId);
        module.Function("scope", static (IServiceProvider scope) => scope.GetRequiredService<Lease>().Id);
        module.Function("sum", static (int a, int b) => checked(a + b));
        module.Function("fail", static (string message) => Fail(message));
        module.Record<Cycle>(static fields => new Cycle()).Field("self", static item => item);
        module.Function("cycle", static () => new Cycle());
        module.Task("get", get);
        module.Task("update", static (User user, IServiceProvider scope, SkathiCaller caller, CancellationToken token) =>
            scope.GetRequiredService<Lease>().UpdateAsync(user, caller, token));
        module.Task("name", static (SkathiCaller caller) => ValueTask.FromResult(caller.IsolateName ?? "page"));
        module.Task("hold", (SkathiCaller caller, CancellationToken token) => users.HoldAsync(caller, token));
        module.Task("cancelled", async (CancellationToken token) =>
        {
            await probe.IsolateCancelled.WaitAsync(token);
            return !probe.AppCancelled.Task.IsCompleted;
        });
        module.Task("immediate", static async (int id) =>
        {
            await Task.Yield();
            return id;
        });
        module.Event<User>("changed");
        module.Event<int>("done");
    }

    private static int Fail(string message) => throw new ApplicationException(message);

    private static void Collect()
    {
        GC.Collect();
        GC.WaitForPendingFinalizers();
        GC.Collect();
    }

    private static void Check(bool success, string message)
    {
        if (!success) throw new Exception(message);
    }

    private sealed record User(int Id, string Name, ReadOnlyMemory<byte> Bytes);
    private sealed class Cycle;

    private sealed class Probe : IDisposable
    {
        internal readonly TaskCompletionSource Waiting = new(TaskCreationOptions.RunContinuationsAsynchronously);
        internal readonly TaskCompletionSource Resume = new(TaskCreationOptions.RunContinuationsAsynchronously);
        internal readonly TaskCompletionSource AppCancelled = new(TaskCreationOptions.RunContinuationsAsynchronously);
        internal readonly SemaphoreSlim IsolateCancelled = new(0, 1);
        internal WeakReference? Count;
        internal WeakReference? Get;
        internal SkathiModuleBuilder? Registration;
        internal int Created;
        internal int Disposed;

        public void Dispose() => IsolateCancelled.Dispose();
    }

    private sealed class Users(Probe probe)
    {
        internal int Count() => 3;

        internal async Task<User> GetAsync(int id, CancellationToken token)
        {
            Check(token.CanBeCanceled, "task token");
            if (id < 0) throw new InvalidOperationException("get failed");
            if (id == 0) throw new OperationCanceledException();
            probe.Waiting.TrySetResult();
            await probe.Resume.Task.WaitAsync(token);
            return new User(id, "Анна\0🌍", ReadOnlyMemory<byte>.Empty);
        }

        internal async Task<bool> HoldAsync(SkathiCaller caller, CancellationToken token)
        {
            try
            {
                await Task.Delay(Timeout.Infinite, token);
                return false;
            }
            finally
            {
                if (token.IsCancellationRequested)
                {
                    if (caller.IsApp) probe.AppCancelled.TrySetResult();
                    else probe.IsolateCancelled.Release();
                }
            }
        }
    }

    private sealed class Lease(Probe probe) : IDisposable, IAsyncDisposable
    {
        private bool disposed;
        internal int Id { get; } = Interlocked.Increment(ref probe.Created);

        internal async ValueTask<User> UpdateAsync(User user, SkathiCaller caller, CancellationToken token)
        {
            await Task.Yield();
            Check(!disposed && caller.IsApp && token.CanBeCanceled, "task context");
            if (user.Id < 0) throw new InvalidOperationException("update failed");
            if (user.Id == 0) throw new OperationCanceledException();
            return user with { Id = user.Id + 1 };
        }

        public void Dispose()
        {
            Check(!disposed, "double disposal");
            disposed = true;
            Interlocked.Increment(ref probe.Disposed);
        }

        public async ValueTask DisposeAsync()
        {
            await Task.Yield();
            Dispose();
        }
    }

    private sealed class Updates(ISkathiHandle ui, Probe probe) : BackgroundService
    {
        protected override async Task ExecuteAsync(CancellationToken stoppingToken)
        {
            await ui.Ready.WaitAsync(stoppingToken);
            await probe.Waiting.Task.WaitAsync(stoppingToken);
            Collect();
            Check(probe.Count!.IsAlive && probe.Get!.IsAlive, "callback collected during a pending task");
            try
            {
                ui.EmitTo("users", "changed", 5);
                throw new Exception("event type mismatch was accepted");
            }
            catch (ArgumentException) { }
            var user = new User(23, "event", "bytes"u8.ToArray());
            Check(ui.EmitTo("users", "changed", user), "first event");
            Check(ui.EmitTo("users", "changed", user), "second event");
            Check(ui.EmitTo("users", "done", 1), "done event");
            probe.Resume.SetResult();
        }
    }
}
