namespace Skathi;

/// <summary>Controls whether the page receives a cookie on cross-site requests.</summary>
public enum SkathiSameSite
{
    /// <summary>Use the cookie jar's default policy.</summary>
    Unspecified,
    /// <summary>Allow cross-site requests for a secure cookie.</summary>
    None,
    /// <summary>Allow top-level safe navigations.</summary>
    Lax,
    /// <summary>Require the same site.</summary>
    Strict
}

/// <summary>Services borrowed on the UI thread for the current host callback.</summary>
public readonly ref partial struct SkathiHostContext
{
    private readonly nint context;
    private readonly Engine engine;
    private readonly ulong generation;

    internal SkathiHostContext(Engine engine, nint context, ulong generation)
    {
        this.engine = engine;
        this.context = context;
        this.generation = generation;
    }

    /// <exception cref="InvalidOperationException">The context is outside its callback.</exception>
    internal nint Native
    {
        get
        {
            Validate();
            return context;
        }
    }

    /// <exception cref="InvalidOperationException">The context is outside its callback.</exception>
    private void Validate()
    {
        if (context == 0 || context != Engine.CurrentContext)
            throw new InvalidOperationException("Use the Skathi context inside its UI callback.");
    }

    private Engine Owner
    {
        get
        {
            Validate();
            return engine;
        }
    }

    /// <summary>The application's root service provider.</summary>
    /// <exception cref="InvalidOperationException">The context is outside its callback.</exception>
    public IServiceProvider Services => Owner.Services;

    /// <summary>The active storage directory, or null when storage is unavailable.</summary>
    /// <exception cref="InvalidOperationException">The context is outside its callback.</exception>
    public string? StorageDirectory => Owner.StorageDirectory;

    /// <summary>Queues owned work on the VM thread. The dispatcher can outlive this callback.</summary>
    /// <exception cref="InvalidOperationException">The context is outside its callback.</exception>
    public ISkathiDispatcher Dispatcher => Owner.Dispatcher;

    /// <summary>The current page number, incremented on full page reload.</summary>
    /// <exception cref="InvalidOperationException">The context is outside its callback.</exception>
    public ulong Generation
    {
        get
        {
            Validate();
            return generation;
        }
    }

    /// <summary>Provisions a cookie in the active profile using the engine's cookie policy.</summary>
    /// <exception cref="InvalidOperationException">The context is outside its callback.</exception>
    /// <exception cref="ArgumentException">The URL or name is empty.</exception>
    /// <exception cref="ArgumentNullException">A required argument is null.</exception>
    /// <exception cref="SkathiException">The jar is unavailable or rejected the cookie.</exception>
    /// <exception cref="OverflowException">The encoded cookie exceeds the native buffer limit.</exception>
    public void SetCookie(string url, string name, string value, string? domain = null, string? path = null,
        bool secure = true, bool httpOnly = true, SkathiSameSite sameSite = SkathiSameSite.Unspecified,
        DateTimeOffset? expires = null)
    {
        ArgumentException.ThrowIfNullOrEmpty(url);
        ArgumentException.ThrowIfNullOrEmpty(name);
        ArgumentNullException.ThrowIfNull(value);
        Engine.SetCookie(Native, url, name, value, domain, path, secure, httpOnly, sameSite, expires);
    }

    /// <summary>Reads an OS-protected secret, returning null if it is absent.</summary>
    /// <exception cref="InvalidOperationException">The context is outside its callback.</exception>
    /// <exception cref="ArgumentNullException">The name is null.</exception>
    /// <exception cref="SkathiException">The name is invalid, storage is unavailable or decryption failed.</exception>
    /// <exception cref="OverflowException">The name or secret exceeds the native buffer limit.</exception>
    public string? ReadSecret(string name)
    {
        ArgumentNullException.ThrowIfNull(name);
        return Engine.Secret(Native, name, null);
    }

    /// <summary>Stores an OS-protected secret in the active profile.</summary>
    /// <exception cref="InvalidOperationException">The context is outside its callback.</exception>
    /// <exception cref="ArgumentNullException">The name or value is null.</exception>
    /// <exception cref="SkathiException">The name is invalid, storage is unavailable or writing failed.</exception>
    /// <exception cref="OverflowException">The name or value exceeds the native buffer limit.</exception>
    public void WriteSecret(string name, string value)
    {
        ArgumentNullException.ThrowIfNull(name);
        ArgumentNullException.ThrowIfNull(value);
        Engine.Secret(Native, name, value);
    }
}

public sealed partial class SkathiBuilder
{
    internal Action<SkathiHostContext>? FrameCallback { get; private set; }
    internal Action<SkathiHostContext>? ReloadCallback { get; private set; }
    internal Action<SkathiHostContext>? ShutdownCallback { get; private set; }

    /// <summary>Runs a short callback on the VM thread before a frame drains.</summary>
    /// <exception cref="ArgumentNullException">The callback is null.</exception>
    public SkathiBuilder OnFrame(Action<SkathiHostContext> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);
        FrameCallback += callback;
        return this;
    }

    /// <summary>Runs after the previous page unloads and before its replacement starts.</summary>
    /// <exception cref="ArgumentNullException">The callback is null.</exception>
    public SkathiBuilder OnReload(Action<SkathiHostContext> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);
        ReloadCallback += callback;
        return this;
    }

    /// <summary>Releases page resources on the VM thread during orderly shutdown.</summary>
    /// <exception cref="ArgumentNullException">The callback is null.</exception>
    public SkathiBuilder OnShutdown(Action<SkathiHostContext> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);
        ShutdownCallback += callback;
        return this;
    }
}
