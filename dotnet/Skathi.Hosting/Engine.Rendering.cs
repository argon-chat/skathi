using System.Runtime.InteropServices;

namespace Skathi;

internal sealed unsafe partial class Engine
{
    private static void CheckRender(in Report report)
    {
        if (report.Status != SkathiStatus.Ok)
            throw new SkathiException(report.Status, report.Message.Decode());
    }

    /// <inheritdoc cref="ISkathiHandle.OpenSurface"/>
    internal static SkathiSurface OpenSurface(Engine engine, string name)
    {
        ArgumentException.ThrowIfNullOrEmpty(name);
        byte* storage = stackalloc byte[StackLimit];
        var buffer = new Buffer(storage, StackLimit);
        try
        {
            using var report = OpenSurfaceNative(engine, buffer.Write(name), out var surface);
            CheckRender(report);
            return new SkathiSurface(surface);
        }
        finally { buffer.Dispose(); }
    }

    /// <inheritdoc cref="SkathiSurface.Info"/>
    internal static SkathiSurfaceInfo SurfaceInfo(SkathiSurface surface)
    {
        using var report = GetSurfaceInfo(surface, out var info);
        CheckRender(report);
        return info;
    }

    /// <inheritdoc cref="SkathiSurface.PresentBgra"/>
    internal static ulong PresentBgra(SkathiSurface surface, ReadOnlySpan<byte> pixels, int width, int height, int stride)
    {
        fixed (byte* bytes = pixels)
        {
            using var report = PresentBgraNative(surface, new Slice(bytes, (nuint)pixels.Length),
                (uint)width, (uint)height, (nuint)stride, out var frame);
            CheckRender(report);
            return frame;
        }
    }

    /// <inheritdoc cref="SkathiSurface.PresentShared"/>
    internal static ulong PresentShared(SkathiSurface surface, SkathiTexture texture)
    {
        using var report = PresentSharedNative(surface, &texture, out var frame);
        CheckRender(report);
        return frame;
    }

    /// <inheritdoc cref="SkathiHostContext.OpenLayer"/>
    internal static SkathiLayer OpenLayer(nint context, string name)
    {
        ArgumentException.ThrowIfNullOrEmpty(name);
        byte* storage = stackalloc byte[StackLimit];
        var buffer = new Buffer(storage, StackLimit);
        try
        {
            using var report = OpenLayerNative(context, buffer.Write(name), out var layer);
            CheckRender(report);
            return new SkathiLayer(layer);
        }
        finally { buffer.Dispose(); }
    }

    [LibraryImport(Library, EntryPoint = "skathi_surface_open")]
    private static partial Report OpenSurfaceNative(Engine engine, Slice name, out nint surface);

    [LibraryImport(Library, EntryPoint = "skathi_surface_info_get")]
    private static partial Report GetSurfaceInfo(SkathiSurface surface, out SkathiSurfaceInfo info);

    [LibraryImport(Library, EntryPoint = "skathi_surface_capabilities")]
    internal static partial SkathiSurfaceCapabilities SurfaceCapabilities(SkathiSurface surface);

    [LibraryImport(Library, EntryPoint = "skathi_surface_present_bgra")]
    private static partial Report PresentBgraNative(SkathiSurface surface, Slice pixels, uint width,
        uint height, nuint stride, out ulong frame);

    [LibraryImport(Library, EntryPoint = "skathi_surface_present_shared")]
    private static partial Report PresentSharedNative(SkathiSurface surface, SkathiTexture* texture, out ulong frame);

    [LibraryImport(Library, EntryPoint = "skathi_surface_clear")]
    internal static partial void ClearSurface(SkathiSurface surface);

    [LibraryImport(Library, EntryPoint = "skathi_surface_release")]
    internal static partial void ReleaseSurface(nint surface);

    [LibraryImport(Library, EntryPoint = "skathi_layer_open")]
    private static partial Report OpenLayerNative(nint context, Slice name, out nint layer);

    [LibraryImport(Library, EntryPoint = "skathi_layer_poll")]
    internal static partial int ReadLayer(SkathiLayer layer, out SkathiLayerChange change);

    [LibraryImport(Library, EntryPoint = "skathi_layer_release")]
    internal static partial void ReleaseLayer(nint layer);
}
