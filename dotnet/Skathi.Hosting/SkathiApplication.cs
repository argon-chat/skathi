using Microsoft.Extensions.Configuration;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Diagnostics.Metrics;
using Microsoft.Extensions.Hosting;
using Microsoft.Extensions.Logging;

namespace Skathi;

/// <summary>Configures Skathi and the .NET Generic Host with one service provider.</summary>
public sealed class SkathiApplicationBuilder : IHostApplicationBuilder
{
    private readonly HostApplicationBuilder host;

    internal SkathiApplicationBuilder(string[] args)
    {
        host = Host.CreateApplicationBuilder(args);
        Skathi = host.AddSkathi().Args(args);
    }

    /// <summary>Skathi startup options and setup callbacks.</summary>
    public SkathiBuilder Skathi { get; }
    /// <inheritdoc/>
    public IServiceCollection Services => host.Services;
    /// <inheritdoc/>
    public IConfigurationManager Configuration => host.Configuration;
    /// <inheritdoc/>
    public IHostEnvironment Environment => host.Environment;
    /// <inheritdoc/>
    public ILoggingBuilder Logging => host.Logging;
    /// <inheritdoc/>
    public IMetricsBuilder Metrics => host.Metrics;
    /// <inheritdoc/>
    public IDictionary<object, object> Properties => ((IHostApplicationBuilder)host).Properties;

    /// <summary>Sets the factory that builds the host's service provider.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="factory"/> is null.</exception>
    public void ConfigureContainer<T>(IServiceProviderFactory<T> factory, Action<T>? configure = null)
        where T : notnull
    {
        ArgumentNullException.ThrowIfNull(factory);
        host.ConfigureContainer(factory, configure);
    }

    /// <summary>Builds the host without starting the engine.</summary>
    /// <exception cref="InvalidOperationException">The host was already built or a required service is missing.</exception>
    /// <exception cref="AggregateException">Service validation failed while building the container.</exception>
    public SkathiApplication Build() => new(host.Build());
}

/// <summary>A .NET host that runs a Skathi application.</summary>
public sealed class SkathiApplication : IHost, IAsyncDisposable
{
    private IHost? host;
    private IHost InnerHost => host ?? throw new ObjectDisposedException(nameof(SkathiApplication));

    internal SkathiApplication(IHost host) => this.host = host;

    /// <summary>True when sk dev selected the dev engine and its SK_DIST slot instead of a payload.</summary>
    public static bool IsDev { get; } = Environment.GetEnvironmentVariable("SK_DOTNET_DEV") == "1";

    /// <summary>Reports the selected engine's host information as JSON without creating the application.</summary>
    /// <exception cref="DllNotFoundException">The production engine or a dependency could not be loaded.</exception>
    /// <exception cref="BadImageFormatException">The engine does not match the process architecture.</exception>
    /// <exception cref="TypeInitializationException">The dev engine could not be loaded.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks the host information export.</exception>
    /// <exception cref="OverflowException">The returned data exceeds the maximum span length.</exception>
    /// <exception cref="SkathiException">The engine failed to describe itself.</exception>
    public static string HostInfo() => Engine.HostInfo();

    /// <summary>Routes process-isolate invocations before user code. The SDK calls this at process entry.</summary>
    /// <exception cref="DllNotFoundException">The engine or a dependency is unavailable.</exception>
    /// <exception cref="BadImageFormatException">The engine does not match the process architecture.</exception>
    /// <exception cref="TypeInitializationException">The dev engine could not be loaded.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine does not support process isolates.</exception>
    public static void RunIsolateHelperIfRequested() => Engine.RunIsolateHelper();

    /// <summary>Creates a Generic Host and passes its arguments to Skathi. Keep them unchanged until startup completes.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="args"/> is null.</exception>
    /// <exception cref="FormatException">The command-line configuration is malformed.</exception>
    /// <exception cref="InvalidDataException">A configuration file contains invalid data.</exception>
    /// <exception cref="IOException">A configuration file could not be read.</exception>
    /// <exception cref="UnauthorizedAccessException">Access to a configuration file was denied.</exception>
    public static SkathiApplicationBuilder CreateBuilder(params string[] args)
    {
        ArgumentNullException.ThrowIfNull(args);
        return new SkathiApplicationBuilder(args);
    }

    /// <summary>The application's service provider.</summary>
    /// <exception cref="ObjectDisposedException">The host has been disposed.</exception>
    public IServiceProvider Services => InnerHost.Services;

    /// <summary>Provides thread-safe access to the application lifecycle.</summary>
    /// <exception cref="ObjectDisposedException">The host has been disposed.</exception>
    /// <exception cref="InvalidOperationException">The handle service is missing.</exception>
    public ISkathiHandle Skathi => Services.GetRequiredService<ISkathiHandle>();

    /// <summary>Starts the hosted services and waits for Skathi startup.</summary>
    /// <exception cref="OperationCanceledException">Startup was canceled or timed out.</exception>
    /// <exception cref="InvalidOperationException">Already started, a required service is missing or macOS requires RunAsync on the main thread.</exception>
    /// <exception cref="ObjectDisposedException">The host has been disposed.</exception>
    /// <exception cref="PlatformNotSupportedException">The process has no matching desktop runtime.</exception>
    /// <exception cref="DllNotFoundException">The engine or a dependency could not be loaded.</exception>
    /// <exception cref="TypeInitializationException">The dev engine could not be loaded.</exception>
    /// <exception cref="BadImageFormatException">The engine does not match the process architecture.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks a required export.</exception>
    /// <exception cref="OverflowException">The encoded options exceed the maximum buffer size.</exception>
    /// <exception cref="SkathiException">The engine rejected startup or a setup callback failed.</exception>
    /// <exception cref="AggregateException">Multiple services failed during startup.</exception>
    public Task StartAsync(CancellationToken cancellationToken = default) => InnerHost.StartAsync(cancellationToken);

    /// <summary>Requests window closure and waits for hosted services to stop.</summary>
    /// <exception cref="OperationCanceledException">Shutdown was canceled or timed out.</exception>
    /// <exception cref="ObjectDisposedException">The host has been disposed.</exception>
    /// <exception cref="AggregateException">Multiple services failed during shutdown.</exception>
    public Task StopAsync(CancellationToken cancellationToken = default) => InnerHost.StopAsync(cancellationToken);

    /// <summary>Runs and disposes the host. On macOS call this on the process main thread, which AppKit takes over.</summary>
    /// <exception cref="OperationCanceledException">Startup or shutdown was canceled or timed out.</exception>
    /// <exception cref="InvalidOperationException">Already started, a required service is missing or AppKit was called off the main thread.</exception>
    /// <exception cref="ObjectDisposedException">The host has been disposed.</exception>
    /// <exception cref="PlatformNotSupportedException">The process has no matching desktop runtime.</exception>
    /// <exception cref="DllNotFoundException">The engine or a dependency could not be loaded.</exception>
    /// <exception cref="TypeInitializationException">The dev engine could not be loaded.</exception>
    /// <exception cref="BadImageFormatException">The engine does not match the process architecture.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks a required export.</exception>
    /// <exception cref="OverflowException">The encoded options exceed the maximum buffer size.</exception>
    /// <exception cref="SkathiException">Startup, a setup callback or the native wait operation failed.</exception>
    /// <exception cref="AggregateException">Multiple hosted services failed.</exception>
    public async Task<int> RunAsync(CancellationToken cancellationToken = default)
    {
        if (OperatingSystem.IsMacOS()) return this.RunSkathiOnMainThread(cancellationToken);
        var completion = Skathi.Completion;
        await HostingAbstractionsHostExtensions.RunAsync(this, cancellationToken).ConfigureAwait(false);
        var exit = await completion.ConfigureAwait(false);
        return !exit.Clean && exit.ExitCode == 0 ? 1 : exit.ExitCode;
    }

    /// <summary>Disposes the host and waits for service cleanup to finish.</summary>
    public void Dispose() => Interlocked.Exchange(ref host, null)?.Dispose();

    /// <summary>Disposes the host and awaits asynchronous service cleanup.</summary>
    public ValueTask DisposeAsync()
    {
        var current = Interlocked.Exchange(ref host, null);
        if (current is IAsyncDisposable asyncHost)
            return asyncHost.DisposeAsync();
        current?.Dispose();
        return ValueTask.CompletedTask;
    }
}

/// <summary>Registers Skathi with an existing Generic Host.</summary>
public static partial class SkathiHostingExtensions
{
    /// <summary>Registers the engine once and returns its configuration builder.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="host"/> is null.</exception>
    /// <exception cref="InvalidOperationException">The services are read-only or the Skathi registration was replaced.</exception>
    public static SkathiBuilder AddSkathi(this IHostApplicationBuilder host)
    {
        ArgumentNullException.ThrowIfNull(host);
        if (host.Properties.TryGetValue(typeof(SkathiBuilder), out var registered))
            return registered as SkathiBuilder
                ?? throw new InvalidOperationException("The Skathi builder registration was replaced.");

        var builder = new SkathiBuilder(host.Services);
        host.Services.AddSingleton(builder);
        host.Services.AddSingleton<SkathiRuntime>();
        host.Services.AddSingleton<SkathiDispatcher>();
        host.Services.AddSingleton<ISkathiDispatcher>(static sp => sp.GetRequiredService<SkathiDispatcher>());
        host.Services.AddSingleton<ISkathiHandle>(static sp => sp.GetRequiredService<SkathiRuntime>().Handle);
        host.Services.AddHostedService<SkathiService>();
        host.Properties.Add(typeof(SkathiBuilder), builder);
        return builder;
    }
}
