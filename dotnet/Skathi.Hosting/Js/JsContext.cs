using System.Runtime.InteropServices;

namespace Skathi;

/// <summary>A thrown JavaScript value with its original page stack.</summary>
public sealed class JsException(string message, string javascriptStack) : Exception(message)
{
    /// <summary>The JavaScript stack captured at the throw site.</summary>
    public string JavaScriptStack { get; } = javascriptStack;
}

/// <summary>An opaque local handle. Use it only with the callback that returned it.</summary>
[StructLayout(LayoutKind.Sequential)]
public readonly struct JsValue
{
    internal readonly ulong Token;
    private readonly ulong index;
}

/// <summary>The JavaScript type before coercion.</summary>
public enum JsKind
{
    /// <summary>Undefined.</summary>
    Undefined,
    /// <summary>Null.</summary>
    Null,
    /// <summary>Boolean.</summary>
    Boolean,
    /// <summary>An integer represented as a JavaScript number.</summary>
    Integer,
    /// <summary>A JavaScript number.</summary>
    Number,
    /// <summary>String.</summary>
    String,
    /// <summary>Symbol.</summary>
    Symbol,
    /// <summary>BigInt.</summary>
    BigInt,
    /// <summary>Object.</summary>
    Object,
    /// <summary>Callable object.</summary>
    Function,
    /// <summary>Array.</summary>
    Array,
    /// <summary>A typed array or DataView.</summary>
    TypedArray,
    /// <summary>ArrayBuffer.</summary>
    ArrayBuffer,
    /// <summary>Promise.</summary>
    Promise
}

/// <summary>Counts registrations and protected values owned by the managed bridge.</summary>
public readonly record struct JsStatistics(int Bindings, int References, int ExternalBuffers);

public readonly ref partial struct SkathiHostContext
{
    /// <summary>Borrows the page's JavaScript context for this callback.</summary>
    /// <exception cref="InvalidOperationException">The callback expired, the thread is wrong or a view is active.</exception>
    public JsContext Js => JsPage.Open(this);

    /// <summary>Publishes a value under a free, non-reserved global name.</summary>
    /// <exception cref="InvalidOperationException">The callback, name or value is invalid.</exception>
    /// <exception cref="JsException">The global property access threw.</exception>
    public void Expose(string name, JsValue value) => Js.Expose(name, value);
}

/// <summary>Thread-confined operations on the current Skathi page. All returned values are callback-local.</summary>
public readonly ref partial struct JsContext
{
    private readonly JsPage page;
    private readonly ulong token;

    internal JsContext(JsPage owner, ulong scope)
    {
        page = owner;
        token = scope;
    }

    private void Validate(JsValue value = default)
    {
        if (page is null || !page.IsCurrent || page.Borrowing || token == 0)
            throw new InvalidOperationException("Use the active VM callback outside a buffer view.");
        if (value.Token != 0 && value.Token != token)
            throw new InvalidOperationException("Retain a JavaScript value before passing it to a different callback.");
    }

    private string? Execute(ref JsRequest request, string? text = null, string? source = null)
    {
        Validate(request.X);
        Validate(request.Y);
        Validate(request.Z);
        return JsNative.Execute(token, ref request, text, source);
    }

    private JsValue Apply(JsRequest request, string? text = null, string? source = null)
    {
        Execute(ref request, text, source);
        return request.X;
    }

    /// <summary>The global object of the live page.</summary>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    public JsValue Global => Apply(new(JsOperation.Global));

    /// <summary>The JavaScript undefined value.</summary>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    public JsValue Undefined => Apply(new(JsOperation.Undefined));

    /// <summary>The JavaScript null value.</summary>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    public JsValue Null => Apply(new(JsOperation.Null));

    /// <summary>Canceled when this page reloads or closes.</summary>
    /// <exception cref="InvalidOperationException">The callback expired or a buffer view is active.</exception>
    public CancellationToken Lifetime { get { Validate(); return page.Closed; } }

    /// <summary>Creates a plain JavaScript object.</summary>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    public JsValue CreateObject() => Apply(new(JsOperation.Object));

    /// <summary>Creates an array of the given length.</summary>
    /// <exception cref="ArgumentOutOfRangeException">The length is negative.</exception>
    /// <exception cref="InvalidOperationException">The context or length is invalid.</exception>
    /// <exception cref="JsException">The array allocation threw.</exception>
    public JsValue CreateArray(int length = 0)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(length);
        return Apply(new(JsOperation.Array) { Kind = (uint)length });
    }

    /// <summary>Creates a JavaScript number.</summary>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    public JsValue Number(double value) => Apply(new(JsOperation.Number) { Number = value });

    /// <summary>Creates a boolean.</summary>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    public JsValue Boolean(bool value) => Apply(new(JsOperation.Boolean) { Kind = value ? 1u : 0u });

    /// <summary>Creates a string, preserving embedded NULs, or JavaScript null.</summary>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    public JsValue String(string? value) => value is null ? Null : Apply(new(JsOperation.String), value);

    /// <summary>Reads the type without converting the value.</summary>
    /// <exception cref="InvalidOperationException">The context or value is invalid.</exception>
    public JsKind Kind(JsValue value)
    {
        var request = new JsRequest(JsOperation.Kind, value);
        Execute(ref request);
        return (JsKind)request.Kind;
    }

    /// <summary>Reads a number without coercion.</summary>
    /// <exception cref="InvalidOperationException">The value is unavailable or is not a number.</exception>
    public double GetNumber(JsValue value)
    {
        var request = new JsRequest(JsOperation.ReadNumber, value);
        Execute(ref request);
        return request.Number;
    }

    /// <summary>Reads a boolean without coercion.</summary>
    /// <exception cref="InvalidOperationException">The value is unavailable or is not a boolean.</exception>
    public bool GetBoolean(JsValue value)
    {
        var request = new JsRequest(JsOperation.ReadBoolean, value);
        Execute(ref request);
        return request.Kind != 0;
    }

    /// <summary>Copies a JavaScript string without coercion.</summary>
    /// <exception cref="InvalidOperationException">The value is unavailable or is not a string.</exception>
    /// <exception cref="OverflowException">The encoded text exceeds the managed span limit.</exception>
    public string GetString(JsValue value)
    {
        var request = new JsRequest(JsOperation.ReadString, value);
        return Execute(ref request)!;
    }

    /// <summary>Reads a named property, including getters.</summary>
    /// <exception cref="InvalidOperationException">The context or object is invalid.</exception>
    /// <exception cref="JsException">The property access threw.</exception>
    public JsValue Get(JsValue target, string name) => Apply(new(JsOperation.Get, target), name);

    /// <summary>Writes a named property.</summary>
    /// <exception cref="InvalidOperationException">The context, object or value is invalid.</exception>
    /// <exception cref="JsException">The property write threw.</exception>
    public void Set(JsValue target, string name, JsValue value) => Apply(new(JsOperation.Set, target, value), name);

    /// <summary>Reads a numeric property.</summary>
    /// <exception cref="InvalidOperationException">The context or object is invalid.</exception>
    /// <exception cref="JsException">The indexed access threw.</exception>
    public JsValue Get(JsValue target, uint index) => Apply(new(JsOperation.GetIndex, target) { Kind = index });

    /// <summary>Writes a numeric property.</summary>
    /// <exception cref="InvalidOperationException">The context, object or value is invalid.</exception>
    /// <exception cref="JsException">The indexed write threw.</exception>
    public void Set(JsValue target, uint index, JsValue value) =>
        Apply(new(JsOperation.SetIndex, target, value) { Kind = index });

    /// <summary>Publishes a value under a free, non-reserved global name.</summary>
    /// <exception cref="InvalidOperationException">The callback, name or value is invalid.</exception>
    /// <exception cref="JsException">The global property access threw.</exception>
    public void Expose(string name, JsValue value) => Apply(new(JsOperation.Expose, value), name);

    /// <summary>Compares two local values using JavaScript strict equality.</summary>
    /// <exception cref="InvalidOperationException">The context or a value is invalid.</exception>
    public bool StrictEquals(JsValue left, JsValue right)
    {
        var request = new JsRequest(JsOperation.Equals, left, right);
        Execute(ref request);
        return request.Kind != 0;
    }

    /// <summary>Calls a function with an explicit receiver.</summary>
    /// <exception cref="InvalidOperationException">The context or a value is invalid.</exception>
    /// <exception cref="JsException">The call threw.</exception>
    public JsValue Call(JsValue function, JsValue receiver, params ReadOnlySpan<JsValue> arguments) =>
        Invoke(new(JsOperation.Call, function, receiver), arguments);

    /// <summary>Invokes a JavaScript constructor.</summary>
    /// <exception cref="InvalidOperationException">The context or a value is invalid.</exception>
    /// <exception cref="JsException">The constructor threw.</exception>
    public JsValue Construct(JsValue constructor, params ReadOnlySpan<JsValue> arguments) =>
        Invoke(new(JsOperation.Construct, constructor), arguments);

    private unsafe JsValue Invoke(JsRequest request, ReadOnlySpan<JsValue> arguments)
    {
        foreach (var arg in arguments) Validate(arg);
        fixed (JsValue* data = arguments)
        {
            request.Data = (byte*)data;
            request.Length = (nuint)arguments.Length;
            return Apply(request);
        }
    }

    /// <summary>Protects a value across callbacks until release or page replacement.</summary>
    /// <exception cref="InvalidOperationException">The context or value is invalid.</exception>
    public JsReference Retain(JsValue value)
    {
        var request = new JsRequest(JsOperation.Retain, value);
        Execute(ref request);
        return new JsReference(page, request.Reference);
    }

    /// <summary>Reopens a protected value as a local of this callback.</summary>
    /// <exception cref="ArgumentNullException">The reference is null.</exception>
    /// <exception cref="InvalidOperationException">The context or page is no longer active.</exception>
    /// <exception cref="ObjectDisposedException">The reference was released.</exception>
    public JsValue Restore(JsReference reference)
    {
        ArgumentNullException.ThrowIfNull(reference);
        Validate();
        return Apply(new(JsOperation.Restore) { Reference = reference.GetId(page) });
    }

    /// <summary>Requests a JavaScript collection and drains pending releases.</summary>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    public void Collect() => Apply(new(JsOperation.Collect));

    /// <summary>Reports live registrations, protected references and external allocations.</summary>
    /// <exception cref="InvalidOperationException">The context cannot be accessed here.</exception>
    public JsStatistics Statistics
    {
        get
        {
            var request = new JsRequest(JsOperation.Statistics);
            Execute(ref request);
            return new JsStatistics((int)request.Kind, (int)request.Reference, (int)request.Number);
        }
    }
}

/// <summary>A protected value. Access requires a fresh callback on its original page.</summary>
public sealed class JsReference : IDisposable, IAsyncDisposable
{
    private readonly JsPage owner;
    private ulong id;

    internal JsReference(JsPage page, ulong value)
    {
        owner = page;
        id = value;
    }

    internal ulong GetId(JsPage page)
    {
        if (!ReferenceEquals(page, owner))
            throw new InvalidOperationException("The JavaScript reference belongs to a different page.");
        ulong value = Volatile.Read(ref id);
        ObjectDisposedException.ThrowIf(value == 0, this);
        return value;
    }

    /// <summary>Releases immediately on the VM thread or queues the release from another thread.</summary>
    public void Dispose()
    {
        var release = DisposeAsync();
        if (!release.IsCompletedSuccessfully) Observe(release);
    }

    private static async void Observe(ValueTask release)
    {
        try { await release.ConfigureAwait(false); }
        catch (Exception error) { Console.Error.WriteLine($"Unable to release a JavaScript reference. {error.Message}"); }
    }

    /// <summary>Awaits release on the VM thread. Reload and shutdown release all page references.</summary>
    /// <exception cref="InvalidOperationException">The VM dispatcher is unavailable.</exception>
    public ValueTask DisposeAsync()
    {
        ulong value = Interlocked.Exchange(ref id, 0);
        if (value == 0 || owner.Closed.IsCancellationRequested || owner.TryRelease(value)) return default;
        return new ValueTask(ReleaseAsync(owner, value));
    }

    private static async Task ReleaseAsync(JsPage page, ulong value)
    {
        try
        {
            await page.PostAsync(js => page.TryRelease(value)).ConfigureAwait(false);
        }
        catch (OperationCanceledException) { }
    }
}
