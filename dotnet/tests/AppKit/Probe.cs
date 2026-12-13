using System.Runtime.InteropServices;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Skathi;

internal static class Probe
{
    internal static int Run(SkathiApplicationBuilder builder, string mode)
    {
        builder.Skathi.OnShutdown(static context => Console.WriteLine("VM shutdown"));
        if (mode == "--setup-error")
            builder.Skathi.Setup(static context =>
            {
                Console.WriteLine("Aborting setup");
                throw new InvalidOperationException("setup rejected");
            });
        if (mode == "--shutdown-error")
            builder.Skathi.OnShutdown(static context => throw new InvalidOperationException("shutdown rejected"));
        if (mode is "--service" or "--quit" or "--shutdown-error")
        {
            builder.Services.AddSingleton(new Request(mode == "--quit"));
            builder.Services.AddHostedService<StopRequest>();
        }

        var host = builder.Build();
        bool rejected = false;
        var attempt = new Thread(() =>
        {
            try { host.RunSkathiOnMainThread(); }
            catch (InvalidOperationException) { rejected = true; }
        });
        attempt.Start();
        attempt.Join();
        if (!rejected) throw new InvalidOperationException("AppKit accepted a worker thread.");
        host.Services.GetRequiredService<IHostApplicationLifetime>().ApplicationStopped.Register(
            static () => Console.WriteLine("Managed services stopped"));
        return host.RunSkathiOnMainThread();
    }

    private sealed record Request(bool Quit);

    private sealed class StopRequest(Request request, Session session, ISkathiDispatcher dispatcher, IHostApplicationLifetime lifetime)
        : BackgroundService
    {
        protected override async Task ExecuteAsync(CancellationToken stoppingToken)
        {
            await session.Started.Task.WaitAsync(stoppingToken);
            var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            using var registration = lifetime.ApplicationStarted.Register(started.SetResult);
            await started.Task.WaitAsync(stoppingToken);
            if (request.Quit)
                await dispatcher.InvokeAsync(static context =>
                {
                    // This is the selector bound to Cmd+Q by the AppKit application menu.
                    nint application = Send(GetClass("NSApplication"), Selector("sharedApplication"));
                    Terminate(application, Selector("terminate:"), 0);
                }, stoppingToken);
            else lifetime.StopApplication();
        }
    }

    private const string ObjC = "/usr/lib/libobjc.A.dylib";

    [DllImport(ObjC, EntryPoint = "objc_getClass")]
    private static extern nint GetClass(string name);

    [DllImport(ObjC, EntryPoint = "sel_registerName")]
    private static extern nint Selector(string name);

    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern nint Send(nint receiver, nint selector);

    [DllImport(ObjC, EntryPoint = "objc_msgSend")]
    private static extern void Terminate(nint receiver, nint selector, nint sender);
}
