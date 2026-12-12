using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Skathi;

internal static class HostContextTests
{
    internal static async Task RunAsync(string payload)
    {
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(30));
        var root = Directory.CreateTempSubdirectory("skathi-context-");
        try
        {
            string granted = Path.Join(root.FullName, "granted.txt");
            string denied = Path.Join(root.FullName, "denied.txt");
            File.WriteAllText(granted, "allowed");
            File.WriteAllText(denied, "private");
            int thread = 0, page = 0, frames = 0, shutdown = 0, queued = 0, drained = 0;
            bool posted = false;
            Task? skipped = null;
            Task? lastQueued = null;
            var reloaded = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var builder = SkathiApplication.CreateBuilder();
            builder.Skathi
                .PayloadFile(payload)
                .Activate(false)
                .Args("context-argument")
                .RequireFeature("fs")
                .RequireFeature("storages")
                .AllowFsRead(granted)
                .Backdrop("none")
                .TextRendering(optimized: true)
                .Module("context", module =>
                {
                    module.Function("page", () => page);
                    module.Function("posted", () => posted);
                    module.Function("granted", () => granted);
                    module.Function("denied", () => denied);
                })
                .Setup(context =>
                {
                    thread = Environment.CurrentManagedThreadId;
                    Check(context.StorageDirectory is not null && context.Generation == 1, "setup page");
                    context.SetCookie("https://example.test/", "host", "a" + new string('b', 1100));
                    try
                    {
                        context.WriteSecret("context-test", "from setup");
                        Check(context.ReadSecret("context-test") == "from setup", "secret round trip");
                    }
                    catch (SkathiException error) when (error.Message.Contains("no OS encryption provider")) { }

                    page = 1;
                    var dispatcher = context.Dispatcher;
                    Check(ReferenceEquals(dispatcher, context.Services.GetRequiredService<ISkathiDispatcher>()), "dispatcher");
                    using var token = new CancellationTokenSource();
                    skipped = dispatcher.InvokeAsync(static context => throw new Exception("canceled work ran"), token.Token);
                    token.Cancel();
                    Action<SkathiHostContext> count = ctx =>
                    {
                        Check(Environment.CurrentManagedThreadId == thread && ctx.Generation == 1, "wrong thread or page");
                        drained++;
                    };
                    bool full = false;
                    for (int i = 0; i < 1100; i++)
                    {
                        try
                        {
                            lastQueued = dispatcher.InvokeAsync(count);
                            queued++;
                        }
                        catch (SkathiException error) when (error.Status == SkathiStatus.QueueFull)
                        {
                            full = true;
                            break;
                        }
                    }
                    Check(full, "dispatch queue did not apply backpressure");
                })
                .OnFrame(context =>
                {
                    Check(thread == Environment.CurrentManagedThreadId, "frame thread");
                    frames++;
                })
                .OnReload(context =>
                {
                    Check(thread == Environment.CurrentManagedThreadId && context.Generation == 2, "reload page");
                    page++;
                    reloaded.SetResult();
                })
                .OnShutdown(context =>
                {
                    Check(thread == Environment.CurrentManagedThreadId && context.Generation == 2, "shutdown page");
                    shutdown++;
                });

            await using var app = builder.Build();
            var handle = app.Skathi;
            var dispatcher = app.Services.GetRequiredService<ISkathiDispatcher>();
            await app.StartAsync(deadline.Token);
            Check(skipped?.IsCanceled == true && thread != Environment.CurrentManagedThreadId, "dispatcher cancellation");
            await reloaded.Task.WaitAsync(deadline.Token);
            Check(lastQueued?.IsCanceled == true && drained < queued, "old page work survived reload");
            try
            {
                await dispatcher.InvokeAsync(static context => throw new ApplicationException("posted"), deadline.Token);
                throw new Exception("lost dispatch exception");
            }
            catch (ApplicationException error) when (error.Message == "posted") { }
            await dispatcher.InvokeAsync(context =>
            {
                Check(context.Generation == 2 && thread == Environment.CurrentManagedThreadId, "dispatch page");
                posted = true;
            }, deadline.Token);

            await app.WaitForShutdownAsync(deadline.Token);
            var exit = await handle.Completion.WaitAsync(deadline.Token);
            Check(exit is { Clean: true, ExitCode: 42 }, exit.Summary);
            Check(page == 2 && frames > 0 && shutdown == 1, "lifecycle");
            try
            {
                await dispatcher.InvokeAsync(static context => { });
                throw new Exception("accepted work after shutdown");
            }
            catch (InvalidOperationException) { }
        }
        finally
        {
            root.Delete(true);
        }
    }

    private static void Check(bool success, string reason)
    {
        if (!success) throw new InvalidOperationException(reason);
    }
}
