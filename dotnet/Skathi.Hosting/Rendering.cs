using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace Skathi;

/// <summary>Rendering paths available on the current device.</summary>
[Flags]
public enum SkathiSurfaceCapabilities : uint
{
    /// <summary>No backend is available.</summary>
    None = 0,
    /// <summary>CPU BGRA8 with straight alpha.</summary>
    Bgra = 1,
    /// <summary>Windows shared textures with keyed mutex synchronization.</summary>
    WindowsKeyed = 2,
    /// <summary>Windows shared textures with a shared fence.</summary>
    WindowsFence = 4,
    /// <summary>macOS IOSurface via a Mach send right.</summary>
    IOSurface = 8
}

/// <summary>A snapshot of the largest element, its frame counters and its latest completed frame.</summary>
[StructLayout(LayoutKind.Sequential)]
public readonly struct SkathiSurfaceInfo
{
    /// <summary>Width in physical pixels.</summary>
    public uint Width { get; }
    /// <summary>Height in physical pixels.</summary>
    public uint Height { get; }
    /// <summary>Window scale factor.</summary>
    public float Scale { get; }
    private uint Visibility { get; }
    /// <summary>True when a visible element or backdrop uses this surface.</summary>
    public bool Visible => Visibility != 0;
    /// <summary>Number of submitted frames.</summary>
    public ulong Presented { get; }
    /// <summary>Number of frames painted by at least one element.</summary>
    public ulong Shown { get; }
    /// <summary>Latest frame ID with a presentation or drop notification.</summary>
    public ulong Completed { get; }
    /// <summary>Frames dropped while this surface was watched.</summary>
    public ulong Dropped { get; }
}

/// <summary>A shared GPU image. The producer owns the NT or Mach handles and may close them after the call.</summary>
[StructLayout(LayoutKind.Sequential)]
public readonly record struct SkathiTexture(
    SkathiSurfaceCapabilities Kind, ulong Handle, ulong Fence = 0, ulong Acquire = 0, ulong Release = 0);

/// <summary>Thread-safe producer for all sk-surface elements of a given name.</summary>
public sealed class SkathiSurface : SafeHandleZeroOrMinusOneIsInvalid
{
    internal SkathiSurface(nint pointer) : base(true) => SetHandle(pointer);

    /// <summary>Query after first paint and again after a device change before allocating shared textures.</summary>
    /// <exception cref="ObjectDisposedException">The surface has been disposed.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks surface capability queries.</exception>
    public SkathiSurfaceCapabilities Capabilities => Engine.SurfaceCapabilities(this);

    /// <summary>Current element size, visibility and frame feedback.</summary>
    /// <exception cref="ObjectDisposedException">The surface has been disposed.</exception>
    /// <exception cref="SkathiException">The engine could not read the surface state.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks surface information queries.</exception>
    public SkathiSurfaceInfo Info => Engine.SurfaceInfo(this);

    /// <summary>Copies a straight-alpha BGRA8 frame, returning its ID. Reuse the bytes immediately after return.</summary>
    /// <exception cref="ArgumentOutOfRangeException">A dimension is nonpositive or the stride is negative.</exception>
    /// <exception cref="OverflowException">The packed stride exceeds the maximum span length.</exception>
    /// <exception cref="ObjectDisposedException">The surface has been disposed.</exception>
    /// <exception cref="SkathiException">The dimensions, stride or pixel count are invalid, or the renderer is closed.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks CPU frame presentation.</exception>
    public ulong PresentBgra(ReadOnlySpan<byte> pixels, int width, int height, int stride = 0)
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(width);
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(height);
        ArgumentOutOfRangeException.ThrowIfNegative(stride);
        return Engine.PresentBgra(this, pixels, width, height, stride == 0 ? checked(width * 4) : stride);
    }

    /// <summary>Submits a shared image. Wait for the release key or fence before reuse. Pass an immutable IOSurface.</summary>
    /// <exception cref="ObjectDisposedException">The surface has been disposed.</exception>
    /// <exception cref="SkathiException">The renderer rejected the image or synchronization values, is busy or has closed.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks shared texture presentation.</exception>
    public ulong PresentShared(SkathiTexture texture) => Engine.PresentShared(this, texture);

    /// <summary>Withdraws the last image.</summary>
    /// <exception cref="ObjectDisposedException">The surface has been disposed.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks the surface clear export.</exception>
    public void Clear() => Engine.ClearSurface(this);

    /// <inheritdoc/>
    protected override bool ReleaseHandle()
    {
        Engine.ReleaseSurface(handle);
        return true;
    }
}

public partial interface ISkathiHandle
{
    /// <summary>Opens a named surface. Call after readiness and dispose the returned producer when finished.</summary>
    /// <exception cref="ArgumentNullException">The name is null.</exception>
    /// <exception cref="ArgumentException">The name is empty or cannot be represented in a UTF-8 span.</exception>
    /// <exception cref="InvalidOperationException">The engine is not running.</exception>
    /// <exception cref="ObjectDisposedException">The engine closed during the call.</exception>
    /// <exception cref="SkathiException">The engine rejected the name or closed.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks surface support.</exception>
    /// <exception cref="OverflowException">The encoded name exceeds the buffer limit.</exception>
    /// <exception cref="OutOfMemoryException">The native allocation failed.</exception>
    SkathiSurface OpenSurface(string name);
}

internal sealed partial class SkathiHandle
{
    /// <inheritdoc/>
    public SkathiSurface OpenSurface(string name) => Engine.OpenSurface(ActiveEngine, name);
}

/// <summary>How an element's layer changed during paint.</summary>
public enum SkathiLayerState : uint
{
    /// <summary>A new or changed visible placement.</summary>
    Placed = 1,
    /// <summary>The element was not visible in this frame.</summary>
    Hidden = 2,
    /// <summary>The layer was removed.</summary>
    Removed = 3
}

/// <summary>Rectangle in physical window pixels.</summary>
[StructLayout(LayoutKind.Sequential)]
public readonly record struct SkathiRect(float X, float Y, float Width, float Height);

/// <summary>Corner radii in physical window pixels.</summary>
[StructLayout(LayoutKind.Sequential)]
public readonly record struct SkathiRadii(float TopLeft, float TopRight, float BottomRight, float BottomLeft);

/// <summary>Placement of a single sk-layer instance. Index zero is the bottom of the stack.</summary>
[StructLayout(LayoutKind.Sequential)]
public readonly record struct SkathiLayerChange(
    ulong Instance, ulong Window, SkathiLayerState State, uint Index, SkathiRect Bounds, SkathiRect Clip,
    SkathiRadii Radii, float Scale, float Opacity);

/// <summary>A nonblocking subscription to the 64 most recent layer placements and removals.</summary>
public sealed class SkathiLayer : SafeHandleZeroOrMinusOneIsInvalid
{
    internal SkathiLayer(nint pointer) : base(true) => SetHandle(pointer);

    /// <summary>Reads the next pending placement from any thread, returning false when the queue is empty.</summary>
    /// <exception cref="ObjectDisposedException">The subscription has been disposed.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks layer polling support.</exception>
    public bool TryRead(out SkathiLayerChange change) => Engine.ReadLayer(this, out change) != 0;

    /// <inheritdoc/>
    protected override bool ReleaseHandle()
    {
        Engine.ReleaseLayer(handle);
        return true;
    }
}

public readonly ref partial struct SkathiHostContext
{
    /// <summary>Registers a layer during setup. Dispose the subscription when the producer stops.</summary>
    /// <exception cref="ArgumentNullException">The name is null.</exception>
    /// <exception cref="ArgumentException">The name is empty or cannot be represented in a UTF-8 span.</exception>
    /// <exception cref="InvalidOperationException">The context has expired or belongs to another thread.</exception>
    /// <exception cref="SkathiException">The engine rejected the registration.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks layer registration.</exception>
    /// <exception cref="OverflowException">The encoded name exceeds the buffer limit.</exception>
    /// <exception cref="OutOfMemoryException">The native allocation failed.</exception>
    public SkathiLayer OpenLayer(string name) => Engine.OpenLayer(Native, name);
}
