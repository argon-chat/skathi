using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;

namespace Skathi;

public static partial class SkathiHostingExtensions
{
    /// <summary>Enters AppKit on the process main thread. The lifecycle thread disposes the host before native exit.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="host"/> is null.</exception>
    /// <exception cref="PlatformNotSupportedException">The process is not running on macOS arm64.</exception>
    /// <exception cref="InvalidOperationException">Called off the main thread, before registering Skathi or after startup.</exception>
    /// <exception cref="ObjectDisposedException">The host has been disposed.</exception>
    /// <exception cref="DllNotFoundException">The engine or a dependency is missing.</exception>
    /// <exception cref="BadImageFormatException">The engine does not match the process architecture.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks the main-thread entry point.</exception>
    /// <exception cref="TypeInitializationException">The dev engine could not be loaded.</exception>
    /// <exception cref="OverflowException">The encoded options exceed the maximum buffer size.</exception>
    /// <exception cref="SkathiException">The application or payload failed validation.</exception>
    public static int RunSkathiOnMainThread(this IHost host, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(host);
        if (!OperatingSystem.IsMacOS() || RuntimeInformation.ProcessArchitecture != Architecture.Arm64)
            throw new PlatformNotSupportedException("Use RunAsync() outside macOS. AppKit requires the osx-arm64 runtime.");
        if (MainThread() == 0)
            throw new InvalidOperationException("Run Skathi on the process main thread before the first await.");
        using (host)
            return host.Services.GetRequiredService<SkathiRuntime>().RunOnMainThread(host, cancellationToken);
    }

    [LibraryImport("/usr/lib/libSystem.B.dylib", EntryPoint = "pthread_main_np")]
    private static partial int MainThread();
}

internal sealed partial class SkathiRuntime
{
    internal int RunOnMainThread(IHost host, CancellationToken token)
    {
        if (Loop is not null) throw new InvalidOperationException("Skathi can only start once.");
        Loop = Handle.Completion;
        using var modules = builder.BindModules(services);
        using var engine = new Engine(modules);
        engine.OnMainThread = () =>
        {
            var lifecycle = Task.Run(() => HostingAbstractionsHostExtensions.RunAsync(host, token));
            try
            {
                Handle.ObserveAppKit(engine);
                lifecycle.GetAwaiter().GetResult();
                Handle.Completion.GetAwaiter().GetResult();
            }
            finally
            {
                modules?.Dispose();
            }
        };
        return engine.Start(builder, services)?.ExitCode ?? 0;
    }
}

internal sealed partial class SkathiHandle
{
    internal void ObserveAppKit(Engine engine)
    {
        try
        {
            exit.SetResult(Observe(engine));
        }
        catch (Exception error)
        {
            ready.TrySetException(error);
            exit.TrySetException(error);
        }
    }
}

internal sealed unsafe partial class Engine
{
    internal Action? OnMainThread { private get; set; }

    private Report LaunchOnMainThread(Options* options)
    {
        var root = new GCHandle<Engine>(this);
        try
        {
            return RunMainNative(options, &Started, GCHandle<Engine>.ToIntPtr(root));
        }
        finally
        {
            // Native entry only returns for a validation or launch failure, before Started.
            root.Dispose();
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Started(nint user, nint borrowed)
    {
        try
        {
            using var root = GCHandle<Engine>.FromIntPtr(user);
            var engine = root.Target!;
            engine.SetHandle(borrowed);
            try
            {
                engine.OnMainThread!();
            }
            finally
            {
                engine.SetHandleAsInvalid();
            }
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"Skathi managed lifecycle failed. {error}");
            Environment.Exit(1);
        }
    }

    [LibraryImport(Library, EntryPoint = "skathi_run_on_main_thread")]
    private static partial Report RunMainNative(Options* options, delegate* unmanaged[Cdecl]<nint, nint, void> started, nint user);
}
