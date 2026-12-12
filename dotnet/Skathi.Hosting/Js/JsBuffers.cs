namespace Skathi;

/// <summary>The element type of the borrowed storage.</summary>
public enum JsBufferKind
{
    /// <summary>An ArrayBuffer with no view.</summary>
    ArrayBuffer,
    /// <summary>Signed bytes.</summary>
    Int8,
    /// <summary>Unsigned bytes.</summary>
    Uint8,
    /// <summary>Clamped unsigned bytes.</summary>
    Uint8Clamped,
    /// <summary>Signed 16-bit integers.</summary>
    Int16,
    /// <summary>Unsigned 16-bit integers.</summary>
    Uint16,
    /// <summary>Signed 32-bit integers.</summary>
    Int32,
    /// <summary>Unsigned 32-bit integers.</summary>
    Uint32,
    /// <summary>Single-precision numbers.</summary>
    Float32,
    /// <summary>Double-precision numbers.</summary>
    Float64,
    /// <summary>Signed 64-bit integers.</summary>
    BigInt64,
    /// <summary>Unsigned 64-bit integers.</summary>
    BigUint64,
    /// <summary>A byte-addressable DataView.</summary>
    DataView,
    /// <summary>Half-precision numbers.</summary>
    Float16
}

/// <summary>Receives just this view's bytes. Reentry into the VM is disabled until return.</summary>
public delegate void JsBufferAccess(Span<byte> bytes, JsBufferKind kind, ulong byteOffset);

public readonly ref partial struct JsContext
{
    /// <summary>Copies the source into a new JavaScript Uint8Array.</summary>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    /// <exception cref="JsException">The JavaScript allocation failed.</exception>
    public unsafe JsValue CopyBytes(ReadOnlySpan<byte> source)
    {
        fixed (byte* bytes = source)
            return Apply(new(JsOperation.Copy) { Data = bytes, Length = (nuint)source.Length });
    }

    /// <summary>Creates an ArrayBuffer over zero-filled native memory released on detach, collection or page reset.</summary>
    /// <exception cref="ArgumentOutOfRangeException">The length is negative.</exception>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    /// <exception cref="JsException">The JavaScript allocation failed.</exception>
    public JsValue CreateExternalBuffer(int byteLength)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(byteLength);
        return Apply(new(JsOperation.External) { Kind = (uint)byteLength });
    }

    /// <summary>Copies the bytes of a private buffer or view into managed storage.</summary>
    /// <exception cref="InvalidOperationException">The value is unavailable, detached, shared or too large.</exception>
    /// <exception cref="ArgumentException">The destination is too short.</exception>
    public unsafe int CopyBytesTo(JsValue value, Span<byte> destination)
    {
        var request = new JsRequest(JsOperation.View, value);
        Execute(ref request);
        var bytes = new ReadOnlySpan<byte>(request.Data, checked((int)request.Length));
        bytes.CopyTo(destination);
        return bytes.Length;
    }

    /// <summary>Borrows native or typed-array storage for synchronous work without any VM reentry.</summary>
    /// <exception cref="ArgumentNullException">The callback is null.</exception>
    /// <exception cref="InvalidOperationException">The value is unavailable, detached, shared or too large.</exception>
    /// <exception cref="Exception">The supplied callback failed.</exception>
    public unsafe void UseBytes(JsValue value, JsBufferAccess callback)
    {
        ArgumentNullException.ThrowIfNull(callback);
        var request = new JsRequest(JsOperation.View, value);
        Execute(ref request);
        page.Borrowing = true;
        try
        {
            callback(new Span<byte>(request.Data, checked((int)request.Length)), (JsBufferKind)request.Kind,
                request.Reference);
        }
        finally { page.Borrowing = false; }
    }

    /// <summary>Detaches a detachable ArrayBuffer and invalidates its views.</summary>
    /// <exception cref="InvalidOperationException">The value is unavailable or cannot be detached.</exception>
    public void Detach(JsValue buffer) => Apply(new(JsOperation.Detach, buffer));
}
