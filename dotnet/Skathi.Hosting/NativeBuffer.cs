using System.Runtime.InteropServices;

namespace Skathi;

/// <summary>A disk-backed File verified by the engine. Only the native path is copied.</summary>
public sealed class HostFile
{
    internal HostFile(string path) => Path = path;

    /// <summary>The native path of the file supplied by the page.</summary>
    public string Path { get; }
}

/// <summary>Exclusive access to native bytes. An argument expires on callback exit or task settlement.</summary>
public sealed class NativeBuffer : IDisposable
{
    private ulong id;
    private readonly bool owned;
    private int accessing;

    internal NativeBuffer(ulong id)
    {
        this.id = id;
        GC.SuppressFinalize(this);
    }

    private NativeBuffer(int length)
    {
        id = Engine.AllocateBuffer(length);
        owned = true;
    }

    /// <summary>Allocates zeroed bytes. Returning or emitting this buffer transfers ownership to JavaScript.</summary>
    /// <exception cref="ArgumentOutOfRangeException">The length is negative.</exception>
    /// <exception cref="SkathiException">The engine could not allocate the buffer.</exception>
    /// <exception cref="DllNotFoundException">The native engine is missing.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks native buffer support.</exception>
    /// <exception cref="BadImageFormatException">The engine does not match the process architecture.</exception>
    /// <exception cref="TypeInitializationException">The development engine could not be loaded.</exception>
    public static NativeBuffer Allocate(int length)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(length);
        return new NativeBuffer(length);
    }

    /// <summary>Uses the bytes without a copy. Do not enter JavaScript or wait for other work inside this callback.</summary>
    /// <remarks>Any callback exception propagates after the bytes are unlocked.</remarks>
    /// <exception cref="ArgumentNullException">The callback is null.</exception>
    /// <exception cref="ObjectDisposedException">The loan ended or the buffer was transferred or disposed.</exception>
    /// <exception cref="InvalidOperationException">Another operation holds the bytes or this is the wrong thread.</exception>
    /// <exception cref="OperationCanceledException">The callback signaled cancellation.</exception>
    /// <exception cref="OverflowException">The buffer exceeds the maximum span length.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks native buffer access.</exception>
    public void Access(Action<Span<byte>> action)
    {
        ArgumentNullException.ThrowIfNull(action);
        if (Interlocked.CompareExchange(ref accessing, 1, 0) != 0)
            throw new InvalidOperationException("The native buffer is in use.");
        try
        {
            ulong current = Volatile.Read(ref id);
            ObjectDisposedException.ThrowIf(current == 0, this);
            Engine.AccessBuffer(current, action);
        }
        finally
        {
            Volatile.Write(ref accessing, 0);
        }
    }

    /// <exception cref="InvalidOperationException">The buffer is borrowed or in use.</exception>
    /// <exception cref="ObjectDisposedException">The buffer was transferred or disposed.</exception>
    internal ulong Move()
    {
        if (!owned)
            throw new InvalidOperationException("Only a host-allocated buffer can be transferred.");
        if (Interlocked.CompareExchange(ref accessing, 1, 0) != 0)
            throw new InvalidOperationException("Finish using the native bytes before transferring them.");
        try
        {
            ulong current = Interlocked.Exchange(ref id, 0);
            ObjectDisposedException.ThrowIf(current == 0, this);
            GC.SuppressFinalize(this);
            return current;
        }
        finally
        {
            Volatile.Write(ref accessing, 0);
        }
    }

    /// <summary>Stops access and releases owned memory after the current span is returned.</summary>
    /// <exception cref="EntryPointNotFoundException">The engine lacks the buffer release export.</exception>
    public void Dispose()
    {
        Release();
        GC.SuppressFinalize(this);
    }

    private void Release()
    {
        ulong current = Interlocked.Exchange(ref id, 0);
        if (owned && current != 0) Engine.ReleaseBuffer(current);
    }

    /// <summary>Releases an untransferred allocation.</summary>
    ~NativeBuffer() => Release();
}

internal sealed unsafe partial class Engine
{
    [StructLayout(LayoutKind.Sequential)]
    private struct BufferView
    {
        internal byte* Data;
        internal nuint Length;
    }

    /// <inheritdoc cref="NativeBuffer.Allocate"/>
    internal static ulong AllocateBuffer(int length)
    {
        ulong id;
        using var report = AllocateNative((nuint)length, &id);
        if (report.Status != SkathiStatus.Ok)
            throw new SkathiException(report.Status, report.Message.Decode());
        return id;
    }

    /// <inheritdoc cref="NativeBuffer.Access"/>
    internal static void AccessBuffer(ulong id, Action<Span<byte>> action)
    {
        BufferView view;
        using var report = LockBuffer(id, &view);
        if (report.Status == SkathiStatus.Closed)
            throw new ObjectDisposedException(nameof(NativeBuffer), report.Message.Decode());
        if (report.Status != SkathiStatus.Ok)
            throw new InvalidOperationException(report.Message.Decode());
        try { action(new Span<byte>(view.Data, checked((int)view.Length))); }
        finally { UnlockBuffer(id); }
    }

    [LibraryImport(Library, EntryPoint = "skathi_buffer_alloc")]
    private static partial Report AllocateNative(nuint length, ulong* id);

    [LibraryImport(Library, EntryPoint = "skathi_buffer_lock")]
    private static partial Report LockBuffer(ulong id, BufferView* bytes);

    [LibraryImport(Library, EntryPoint = "skathi_buffer_unlock")]
    private static partial void UnlockBuffer(ulong id);

    [LibraryImport(Library, EntryPoint = "skathi_buffer_release")]
    internal static partial void ReleaseBuffer(ulong id);
}
