using Microsoft.Extensions.Hosting;

namespace Skathi;

/// <summary>Reports how the application or desktop launch ended.</summary>
/// <param name="ExitCode">Native exit code.</param>
/// <param name="Clean">Whether shutdown completed within its deadline without an engine failure.</param>
/// <param name="Summary">The engine's shutdown or launch diagnostic.</param>
/// <param name="LaunchExit">Whether desktop launch finished before a new UI was started.</param>
public sealed record SkathiExit(int ExitCode, bool Clean, string Summary, bool LaunchExit = false);

/// <summary>Controls the Skathi application from any thread.</summary>
public partial interface ISkathiHandle
{
    /// <summary>Completes after boot, or returns false when desktop launch finished without a new window.</summary>
    /// <exception cref="OperationCanceledException">The host was disposed before startup.</exception>
    /// <exception cref="SkathiException">The engine rejected startup or a setup callback failed.</exception>
    /// <exception cref="PlatformNotSupportedException">The process has no matching desktop runtime.</exception>
    /// <exception cref="DllNotFoundException">The engine or a dependency could not be loaded.</exception>
    /// <exception cref="TypeInitializationException">The dev engine could not be loaded.</exception>
    /// <exception cref="BadImageFormatException">The engine does not match the process architecture.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks a required export.</exception>
    /// <exception cref="OverflowException">The encoded options exceed the maximum buffer size.</exception>
    Task<bool> Ready { get; }

    /// <summary>Completes when the engine reports its exit. An unclean shutdown is returned as a result.</summary>
    /// <exception cref="OperationCanceledException">The host was disposed before startup.</exception>
    /// <exception cref="SkathiException">Startup, a setup callback or the native wait operation failed.</exception>
    /// <exception cref="PlatformNotSupportedException">The process has no matching desktop runtime.</exception>
    /// <exception cref="DllNotFoundException">The engine or a dependency could not be loaded.</exception>
    /// <exception cref="TypeInitializationException">The dev engine could not be loaded.</exception>
    /// <exception cref="BadImageFormatException">The engine does not match the process architecture.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks a required export.</exception>
    /// <exception cref="OverflowException">The encoded options exceed the maximum buffer size.</exception>
    Task<SkathiExit> Completion { get; }

    /// <summary>Queues a request to show the window. Returns false if the engine cannot accept it.</summary>
    /// <exception cref="EntryPointNotFoundException">The engine lacks the show export.</exception>
    bool Show();

    /// <summary>Queues a declared event from any thread. Returns false before readiness and during shutdown.</summary>
    /// <exception cref="ArgumentNullException">The module or event name is null.</exception>
    /// <exception cref="ArgumentException">A name or event is invalid, the type differs or the payload is nested too deeply.</exception>
    /// <exception cref="ArgumentOutOfRangeException">A number is not finite or exceeds the JS safe integer range.</exception>
    /// <exception cref="OverflowException">The encoded data exceeds the buffer size limit.</exception>
    /// <exception cref="OutOfMemoryException">The native allocation failed.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks the event export.</exception>
    /// <exception cref="ObjectDisposedException">A native buffer has already been released or transferred.</exception>
    /// <exception cref="InvalidOperationException">A native buffer is borrowed or still in use.</exception>
    /// <exception cref="NotSupportedException">HostFile can only be used as an argument.</exception>
    /// <exception cref="SkathiException">The engine rejected the event.</exception>
    bool EmitTo<T>(string module, string eventName, T value);

    /// <summary>Requests closure without waiting for shutdown, including during startup.</summary>
    /// <exception cref="EntryPointNotFoundException">The engine lacks the close export.</exception>
    void Close();
}

internal sealed partial class SkathiRuntime(SkathiBuilder builder, IServiceProvider services) : IDisposable
{
    internal SkathiHandle Handle { get; } = new();
    internal Task? Loop { get; private set; }

    /// <exception cref="InvalidOperationException">The engine was already started or AppKit must be entered from the main thread.</exception>
    /// <exception cref="TaskSchedulerException">The scheduler could not start the engine thread.</exception>
    internal void Start()
    {
        if (OperatingSystem.IsMacOS())
        {
            if (Loop is null)
                throw new InvalidOperationException("Call RunSkathiOnMainThread() on the process main thread for AppKit.");
            return;
        }
        if (Loop is not null)
            throw new InvalidOperationException("Skathi can only start once.");

        Loop = Task.Factory.StartNew(Run, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
    }

    private void Run() => Handle.Run(builder, services);

    public void Dispose()
    {
        Handle.Close();
        if (Loop is null)
            Handle.Cancel();
    }
}

internal sealed partial class SkathiHandle : ISkathiHandle
{
    private readonly Lock gate = new();
    private readonly TaskCompletionSource<bool> ready = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly TaskCompletionSource<SkathiExit> exit = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private Engine? activeEngine;
    private bool closing;

    /// <exception cref="InvalidOperationException">The engine is not running.</exception>
    internal Engine ActiveEngine
    {
        get
        {
            lock (gate)
                return !closing && activeEngine is not null ? activeEngine
                    : throw new InvalidOperationException("Start Skathi and await Ready before using this handle.");
        }
    }

    public Task<bool> Ready => ready.Task;
    public Task<SkathiExit> Completion => exit.Task;

    /// <inheritdoc/>
    public bool Show()
    {
        lock (gate)
            return !closing && activeEngine is not null && Engine.Show(activeEngine) != 0;
    }

    /// <inheritdoc/>
    public bool EmitTo<T>(string module, string eventName, T value)
    {
        SkathiModuleBuilder.CheckName(module);
        SkathiModuleBuilder.CheckName(eventName);
        Engine current;
        lock (gate)
        {
            if (closing || activeEngine is null || !Ready.IsCompletedSuccessfully) return false;
            current = activeEngine;
        }
        return current.Emit(module, eventName, value);
    }

    /// <inheritdoc/>
    public void Close()
    {
        lock (gate)
        {
            closing = true;
            if (activeEngine is not null)
                Engine.RequestClose(activeEngine);
        }
    }

    internal void Run(SkathiBuilder builder, IServiceProvider services)
    {
        try
        {
            var result = RunEngine(builder, services);
            exit.SetResult(result);
            if (result.LaunchExit) ready.SetResult(false);
        }
        catch (Exception error)
        {
            exit.TrySetException(error);
            ready.TrySetException(error);
        }
    }

    private SkathiExit RunEngine(SkathiBuilder builder, IServiceProvider services)
    {
        using var modules = builder.BindModules(services);
        using var engine = new Engine(modules);
        return engine.Start(builder, services) ?? Observe(engine);
    }

    internal SkathiExit Observe(Engine engine)
    {
        try
        {
            lock (gate)
            {
                activeEngine = engine;
                if (closing)
                    Engine.RequestClose(engine);
            }

            engine.WaitReady();
            ready.SetResult(true);
            return engine.Wait();
        }
        finally
        {
            lock (gate)
                activeEngine = null;
        }
    }

    internal void Cancel()
    {
        exit.TrySetCanceled();
        ready.TrySetCanceled();
    }
}

internal sealed class SkathiService(SkathiRuntime runtime, IHostApplicationLifetime lifetime)
    : IHostedLifecycleService, IDisposable
{
    private CancellationTokenRegistration starting;
    private CancellationTokenRegistration stopping;

    /// <exception cref="InvalidOperationException">The engine was already started or AppKit must be entered from the main thread.</exception>
    /// <exception cref="TaskSchedulerException">The scheduler could not start the engine thread.</exception>
    public Task StartingAsync(CancellationToken cancellationToken)
    {
        // Start before any hosted service waits for the UI in StartAsync.
        Action close = runtime.Handle.Close;
        starting = cancellationToken.Register(close);
        stopping = lifetime.ApplicationStopping.Register(close);
        runtime.Start();
        return Task.CompletedTask;
    }

    /// <inheritdoc cref="SkathiApplication.StartAsync"/>
    public Task StartAsync(CancellationToken cancellationToken) => runtime.Handle.Ready.WaitAsync(cancellationToken);

    public Task StartedAsync(CancellationToken cancellationToken)
    {
        starting.Dispose();
        runtime.Loop!.ConfigureAwait(false).GetAwaiter().OnCompleted(lifetime.StopApplication);
        return Task.CompletedTask;
    }

    public Task StoppingAsync(CancellationToken cancellationToken)
    {
        runtime.Handle.Close();
        return Task.CompletedTask;
    }

    /// <exception cref="OperationCanceledException">Shutdown was canceled or timed out.</exception>
    public Task StopAsync(CancellationToken cancellationToken) =>
        runtime.Loop?.WaitAsync(cancellationToken) ?? Task.CompletedTask;

    public Task StoppedAsync(CancellationToken cancellationToken) => Task.CompletedTask;

    public void Dispose()
    {
        starting.Dispose();
        stopping.Dispose();
    }
}
