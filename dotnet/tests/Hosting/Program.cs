using System.Buffers;
using System.Diagnostics;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Skathi;

var mode = args[0];
var payload = args[1];
if (mode == "context")
{
    await HostContextTests.RunAsync(payload);
    Console.WriteLine("Context host returned");
    return;
}

if (mode == "generated")
{
    await Generated.GeneratedModules.RunAsync(payload);
    Console.WriteLine("Generated host returned");
    return;
}

if (mode == "modules")
{
    await ManagedModules.RunAsync(payload);
    Console.WriteLine("Managed host returned");
    return;
}

if (mode == "contracts")
{
    var configuration = SkathiApplication.CreateBuilder();
    var options = configuration.Skathi;
    Throws<ArgumentNullException>(() => SkathiApplication.CreateBuilder(null!));
    Throws<ArgumentNullException>(() => SkathiHostingExtensions.AddSkathi(null!));
    Throws<ArgumentNullException>(() => configuration.ConfigureContainer<IServiceCollection>(null!));
    Throws<ArgumentNullException>(() => options.PayloadFile(null!));
    Throws<ArgumentException>(() => options.PayloadFile("bad\0path"));
    Throws<ArgumentException>(() => options.DataDir(""));
    Throws<ArgumentException>(() => options.InspectorExe(" "));
    Throws<ArgumentNullException>(() => options.Args(null!));
    Throws<ArgumentNullException>(() => options.Setup(null!));
    Throws<ArgumentNullException>(() => options.OnFrame(null!));
    Throws<ArgumentNullException>(() => options.OnReload(null!));
    Throws<ArgumentNullException>(() => options.OnShutdown(null!));
    Throws<NotSupportedException>(() => options.RequireFeature("unavailable-feature"));
    Throws<ArgumentException>(() => options.AllowFsRead("bad\0path"));
    Throws<ArgumentException>(() => options.AllowHid(new SkathiDevice(10, Usage: 1)));
    Throws<ArgumentException>(() => options.AllowUsb(new SkathiDevice(10, Interface: 1)));
    Throws<ArgumentException>(() => options.AllowSerialUsb(new SkathiDevice(10, SerialNumber: "")));
    Throws<ArgumentException>(() => options.AllowUsb(new SkathiDevice(10, SerialNumber: "a\0b")));
    Throws<InvalidOperationException>(static () => default(SkathiHostContext).ReadSecret("expired"));
    Throws<ArgumentNullException>(() => options.Module("users", (Action<SkathiModuleBuilder>)null!));
    Throws<ArgumentException>(() => options.Module("bad\0name", static module => { }));
    options.Module("users", static module => { });
    Throws<ArgumentException>(() => options.Module("users", static module => { }));
    Throws<ArgumentOutOfRangeException>(() => options.PayloadBytes(default));
    var app = configuration.Build();
    Throws<InvalidOperationException>(() => configuration.Build());
    await app.DisposeAsync();
    Throws<ObjectDisposedException>(() => app.Services.GetRequiredService<ISkathiHandle>());
    Throws<ObjectDisposedException>(() => app.StartAsync());
    Throws<ObjectDisposedException>(() => app.StopAsync());
    Console.WriteLine("Managed host returned");
    return;
}

if (mode == "dispose")
{
    var app = SkathiApplication.CreateBuilder().Build();
    var handle = app.Skathi;
    await app.DisposeAsync();
    Check(handle.Ready.IsCanceled && handle.Completion.IsCanceled, "dispose before start");
    Console.WriteLine("Managed host returned");
    return;
}

var builder = Host.CreateApplicationBuilder();
builder.Services.AddSingleton<Probe>();
builder.Services.AddHostedService<Worker>();
var skathi = builder.AddSkathi().Visible(false).Activate(false);
if (mode is "primary" or "secondary") skathi.DesktopLaunch();
Check(ReferenceEquals(skathi, builder.AddSkathi()), "duplicate registration");

var setup = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
var resume = new ManualResetEventSlim();
skathi.Setup(ctx =>
{
    GC.Collect();
    var instance = ctx.Services.GetRequiredService<Probe>();
    instance.Storage = ctx.StorageDirectory;
    instance.Setups++;
    if (mode == "fail") throw new ApplicationException("setup rejected");
    if (mode == "cancel")
    {
        setup.SetResult();
        Check(resume.Wait(TimeSpan.FromSeconds(10)), "startup control timed out");
    }
});
using var input = mode is "quit" or "invalid" ? File.OpenRead(payload) : null;
int length = mode == "invalid" ? 3 : checked((int)(input?.Length ?? 0));
using var buffer = input is null ? null : MemoryPool<byte>.Shared.Rent(length);
if (buffer is not null)
{
    var bytes = buffer.Memory[..length];
    input!.ReadExactly(bytes.Span);
    skathi.PayloadBytes(bytes).Args(args.AsMemory(2));
}
else
{
    skathi.PayloadFile(payload);
}

var host = builder.Build();
var ui = host.Services.GetRequiredService<ISkathiHandle>();
var probe = host.Services.GetRequiredService<Probe>();
using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(25));
try
{
    if (mode == "cancel")
    {
        using var cancel = CancellationTokenSource.CreateLinkedTokenSource(deadline.Token);
        var starting = host.StartAsync(cancel.Token);
        await setup.Task.WaitAsync(deadline.Token);
        cancel.Cancel();
        resume.Set();
        try
        {
            await starting;
            throw new Exception("Startup ignored cancellation");
        }
        catch (OperationCanceledException) when (cancel.IsCancellationRequested) { }
        await ui.Completion.WaitAsync(deadline.Token);
    }
    else if (mode == "secondary")
    {
        await host.StartAsync(deadline.Token);
        Check(!await ui.Ready && probe.Setups == 0, "forwarded launch ran the application");
        await host.WaitForShutdownAsync(deadline.Token);
        Check(await ui.Completion is { LaunchExit: true, ExitCode: 0 }, "launch was not forwarded");
    }
    else
    {
        await host.StartAsync(deadline.Token);
        Check(probe.Setups == 1 && probe.Started && !string.IsNullOrEmpty(probe.Storage), "setup and service DI");
        if (mode == "primary")
        {
            using var child = Process.Start(new ProcessStartInfo(Environment.ProcessPath!)
            {
                ArgumentList = { "secondary", payload },
                UseShellExecute = false,
                CreateNoWindow = true
            })!;
            await child.WaitForExitAsync(deadline.Token);
            Check(child.ExitCode == 0, "secondary process failed");
            ui.Close();
        }
        if (mode == "stop")
        {
            Check(ui.Show(), "show after readiness");
            host.Services.GetRequiredService<IHostApplicationLifetime>().StopApplication();
        }
        await host.WaitForShutdownAsync(deadline.Token);
        var exit = await ui.Completion;
        Check(exit.Clean && exit.ExitCode == (mode == "quit" ? 42 : 0), exit.Summary);
        Check(!ui.Show() && probe.Stops == 1, "service shutdown");
    }
    Check(mode is "stop" or "quit" or "cancel" or "primary" or "secondary", "expected startup failure");
}
catch (SkathiException error) when (mode is "fail" or "invalid")
{
    Check(ui.Ready.IsFaulted && ui.Completion.IsFaulted, "failed startup left a waiter pending");
    Check(ui.Completion.Exception!.InnerException == error, "inconsistent startup error");
    if (mode == "fail")
        Check(error.Status == SkathiStatus.StartError && error.InnerException?.Message == "setup rejected", "setup error");
    else
        Check(error.Status == SkathiStatus.PayloadError && probe.Setups == 0, "payload error");
}
finally
{
    resume.Set();
    host.Dispose();
    resume.Dispose();
}
Check(probe.Disposals == 1, "DI disposal");
Console.WriteLine("Managed host returned");

static void Check(bool success, string message)
{
    if (!success) throw new Exception(message);
}

static void Throws<T>(Action action) where T : Exception
{
    try { action(); }
    catch (T) { return; }
    throw new Exception($"Expected {typeof(T).Name}");
}

sealed class Probe : IDisposable
{
    internal string? Storage;
    internal int Setups;
    internal bool Started;
    internal int Stops;
    internal int Disposals;
    public void Dispose() => Disposals++;
}

sealed class Worker(ISkathiHandle ui, Probe instance) : IHostedService
{
    public async Task StartAsync(CancellationToken cancellationToken)
    {
        instance.Started = await ui.Ready.WaitAsync(cancellationToken) && instance.Setups == 1;
    }

    public Task StopAsync(CancellationToken cancellationToken)
    {
        instance.Stops++;
        return Task.CompletedTask;
    }
}
