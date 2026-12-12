using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.DependencyInjection.Extensions;

namespace Skathi;

/// <summary>Services available on the UI thread during setup.</summary>
public readonly ref struct SkathiHostContext
{
    internal SkathiHostContext(IServiceProvider services, string? storageDirectory)
    {
        Services = services;
        StorageDirectory = storageDirectory;
    }

    /// <summary>The application's root service provider.</summary>
    public IServiceProvider Services { get; }

    /// <summary>The active storage directory, or null when storage is unavailable.</summary>
    public string? StorageDirectory { get; }
}

/// <summary>Configures a single Skathi engine before the host starts.</summary>
public sealed class SkathiBuilder
{
    private List<ModuleSetup>? modules;
    private bool started;

    private readonly IServiceCollection services;

    internal SkathiBuilder(IServiceCollection services) => this.services = services;

    internal string? PayloadPath { get; private set; }
    internal ReadOnlyMemory<byte> Payload { get; private set; }
    internal string? DataDirectory { get; private set; }
    internal string? InspectorPath { get; private set; }
    internal ReadOnlyMemory<string> Arguments { get; private set; }
    internal bool IsVisible { get; private set; } = true;
    internal bool ShouldActivate { get; private set; } = true;
    internal bool UseDesktopLaunch { get; private set; }
    internal bool? Encrypted { get; private set; }
    internal Action<SkathiHostContext>? OnSetup { get; private set; }

    internal readonly record struct ModuleSetup(string Name, Action<SkathiModuleBuilder, IServiceProvider> Configure);

    /// <summary>Registers a generated module as a singleton in this host unless it already has a registration.</summary>
    /// <exception cref="ArgumentNullException">The module supplies a null name.</exception>
    /// <exception cref="ArgumentException">The module name is invalid or already registered.</exception>
    /// <exception cref="InvalidOperationException">The host is built or the engine has already started.</exception>
    public SkathiBuilder Module<T>() where T : class, ISkathiModule<T>
    {
        if (services.IsReadOnly) throw new InvalidOperationException("Register native modules before building the host.");
        Module(T.ModuleName, static (module, provider) => provider.GetRequiredService<T>().Configure(module));
        services.TryAddSingleton<T>(T.Create);
        return this;
    }

    /// <summary>Configures a native module once at startup. Captured state lives until shutdown.</summary>
    /// <exception cref="ArgumentNullException">The name or configuration callback is null.</exception>
    /// <exception cref="ArgumentException">The module name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder Module(string name, Action<SkathiModuleBuilder> configure)
    {
        ArgumentNullException.ThrowIfNull(configure);
        return Module(name, (module, services) => configure(module));
    }

    /// <summary>Configures a module once with the host's root provider. Inject IServiceProvider into a handler for a per-call scope.</summary>
    /// <exception cref="ArgumentNullException">The name or configuration callback is null.</exception>
    /// <exception cref="ArgumentException">The module name is blank, contains a NUL or is duplicated.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder Module(string name, Action<SkathiModuleBuilder, IServiceProvider> configure)
    {
        ArgumentNullException.ThrowIfNull(configure);
        SkathiModuleBuilder.CheckName(name);
        if (started) throw new InvalidOperationException("Register native modules before starting the host.");
        modules ??= new();
        foreach (var existing in modules)
            if (existing.Name == name)
                throw new ArgumentException($"The native module '{name}' is already registered.", nameof(name));
        modules.Add(new ModuleSetup(name, configure));
        return this;
    }

    /// <exception cref="SkathiException">A module configuration callback failed.</exception>
    internal ModuleSet? BindModules(IServiceProvider services)
    {
        started = true;
        var registrations = modules;
        modules = null;
        return registrations is null ? null : new ModuleSet(registrations, services);
    }

    /// <summary>Selects a payload file. The engine opens it at startup.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="path"/> is null.</exception>
    /// <exception cref="ArgumentException">The path is empty, invalid or cannot be resolved.</exception>
    /// <exception cref="PathTooLongException">The resolved path exceeds the system limit.</exception>
    public SkathiBuilder PayloadFile(string path)
    {
        PayloadPath = Path.GetFullPath(path);
        Payload = default;
        return this;
    }

    /// <summary>Uses the supplied payload. Keep its memory valid and unchanged until startup completes.</summary>
    /// <exception cref="ArgumentOutOfRangeException"><paramref name="payload"/> is empty.</exception>
    public SkathiBuilder PayloadBytes(ReadOnlyMemory<byte> payload)
    {
        ArgumentOutOfRangeException.ThrowIfZero(payload.Length);
        Payload = payload;
        PayloadPath = null;
        return this;
    }

    /// <summary>Sets the profile root for application storage and caches.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="path"/> is null.</exception>
    /// <exception cref="ArgumentException">The path is empty, invalid or cannot be resolved.</exception>
    /// <exception cref="PathTooLongException">The resolved path exceeds the system limit.</exception>
    public SkathiBuilder DataDir(string path)
    {
        DataDirectory = Path.GetFullPath(path);
        return this;
    }

    /// <summary>Sets the executable used to open the inspector.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="path"/> is null.</exception>
    /// <exception cref="ArgumentException">The path is empty, invalid or cannot be resolved.</exception>
    /// <exception cref="PathTooLongException">The resolved path exceeds the system limit.</exception>
    public SkathiBuilder InspectorExe(string path)
    {
        InspectorPath = Path.GetFullPath(path);
        return this;
    }

    /// <summary>Passes application arguments by reference. Keep them unchanged until startup completes.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="args"/> is null.</exception>
    public SkathiBuilder Args(params string[] args)
    {
        ArgumentNullException.ThrowIfNull(args);
        return Args(args.AsMemory());
    }

    /// <summary>Passes an argument slice without copying. Keep it valid and unchanged until startup completes.</summary>
    public SkathiBuilder Args(ReadOnlyMemory<string> args)
    {
        Arguments = args;
        return this;
    }

    /// <summary>Controls whether the main window is shown at startup.</summary>
    public SkathiBuilder Visible(bool visible)
    {
        IsVisible = visible;
        return this;
    }

    /// <summary>Controls whether the application requests focus at startup.</summary>
    public SkathiBuilder Activate(bool activate)
    {
        ShouldActivate = activate;
        return this;
    }

    /// <summary>Uses the process command line and desktop single-instance policy, ignoring explicit arguments.</summary>
    public SkathiBuilder DesktopLaunch(bool enabled = true)
    {
        UseDesktopLaunch = enabled;
        return this;
    }

    /// <summary>Sets the storage encryption policy for this profile.</summary>
    public SkathiBuilder StorageEncrypted(bool encrypted)
    {
        Encrypted = encrypted;
        return this;
    }

    /// <summary>Registers a UI-thread callback after storage and window creation and before application JS.</summary>
    /// <exception cref="ArgumentNullException"><paramref name="setup"/> is null.</exception>
    public SkathiBuilder Setup(Action<SkathiHostContext> setup)
    {
        ArgumentNullException.ThrowIfNull(setup);
        OnSetup += setup;
        return this;
    }
}
