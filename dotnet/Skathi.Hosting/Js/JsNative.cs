using System.Buffers;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;

namespace Skathi;

internal enum JsOperation : uint
{
    Undefined = 1, Null, Boolean, Number, String, Global, Object, Array, Kind, ReadNumber, ReadBoolean, ReadString,
    Get, Set, GetIndex, SetIndex, Expose, Call, Construct, Retain, Restore, Release, Error, Promise, Exception,
    Equals, Collect, Statistics, Instance, Close, Accessor, Copy, External, View, Detach,
    ProvideModule, ImportModule, LoadModule, ModuleNamespace, ForgetModule
}

[StructLayout(LayoutKind.Sequential)]
internal unsafe struct JsRequest(JsOperation op, JsValue x = default, JsValue y = default, JsValue z = default)
{
    internal JsOperation Op = op;
    internal uint Kind;
    internal JsValue X = x, Y = y, Z = z;
    internal Engine.Slice Text;
    internal byte* Data;
    internal nuint Length;
    internal ulong Reference;
    internal double Number;
}

[StructLayout(LayoutKind.Sequential)]
internal unsafe struct JsBinding
{
    internal nint User;
    internal delegate* unmanaged[Cdecl]<nint, ulong, JsValue, JsValue*, nuint, JsValue*, int> Invoke;
    internal delegate* unmanaged[Cdecl]<nint, void> Release;
    internal ulong Brand;
}

internal static unsafe partial class JsNative
{
    [LibraryImport(Engine.Library, EntryPoint = "skathi_js_open")]
    internal static partial ulong Open(nint host, ulong generation, delegate* unmanaged[Cdecl]<ulong, void> reset);

    [LibraryImport(Engine.Library, EntryPoint = "skathi_js_apply")]
    private static partial Engine.Report Apply(ulong token, ref JsRequest request);

    [LibraryImport(Engine.Library, EntryPoint = "skathi_js_bind")]
    private static partial Engine.Report Bind(ulong token, ref JsRequest request, JsBinding binding);

    internal static string? Execute(ulong token, ref JsRequest request, string? text = null,
        string? source = null, JsRegistration? registration = null)
    {
        if (text is null)
        {
            using var report = Apply(token, ref request);
            return Check(report);
        }

        int prefix = Encoding.UTF8.GetByteCount(text);
        int size = checked(prefix + (source is null ? 0 : Encoding.UTF8.GetByteCount(source)));
        byte[]? rented = null;
        Span<byte> bytes = size <= 768 ? stackalloc byte[size] : (rented = ArrayPool<byte>.Shared.Rent(size));
        try
        {
            Encoding.UTF8.GetBytes(text, bytes);
            if (source is not null) Encoding.UTF8.GetBytes(source, bytes[prefix..]);
            fixed (byte* data = bytes)
            {
                request.Text = new Engine.Slice(data, (nuint)prefix);
                if (source is not null)
                {
                    request.Data = data + prefix;
                    request.Length = (nuint)(size - prefix);
                }
                using var report = registration is null ? Apply(token, ref request) : Bind(token, ref request, registration.Allocate());
                return Check(report);
            }
        }
        finally
        {
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    private static string? Check(Engine.Report report)
    {
        if (report.Status == SkathiStatus.Ok)
            return report.Message.IsNull ? null : report.Message.Decode();
        if (report.Status == SkathiStatus.JavaScriptException)
        {
            var bytes = report.Message.Bytes;
            int prefix = report.ExitCode;
            throw new JsException(Encoding.UTF8.GetString(bytes[..prefix]), Encoding.UTF8.GetString(bytes[prefix..]));
        }
        throw new InvalidOperationException(report.Message.Decode());
    }
}

internal sealed class JsPage(ulong generation, ISkathiDispatcher dispatcher)
{
    [ThreadStatic] private static JsPage? current;
    private readonly CancellationTokenSource closed = new();

    internal ulong Generation => generation;
    internal CancellationToken Closed => closed.Token;
    internal bool Borrowing { get; set; }
    internal bool IsCurrent => ReferenceEquals(current, this) && !Closed.IsCancellationRequested;
    internal static JsPage Current => current ?? throw new InvalidOperationException("The JavaScript page has closed.");

    internal static unsafe JsContext Open(SkathiHostContext host)
    {
        ulong token = JsNative.Open(host.Native, host.Generation, &Reset);
        if (token == 0) throw new InvalidOperationException("JavaScript access requires a live host callback.");
        var page = current ??= new JsPage(host.Generation, host.Dispatcher);
        if (page.Generation != host.Generation || page.Borrowing)
            throw new InvalidOperationException("The page changed or a buffer view is active.");
        return new JsContext(page, token);
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Reset(ulong generation)
    {
        try
        {
            if (current is not { } page || page.Generation != generation) return;
            current = null;
            page.closed.CancelAsync();
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"Unable to cancel pending JavaScript work. {error.Message}");
        }
    }

    internal unsafe bool TryRelease(ulong id)
    {
        if (!IsCurrent || Borrowing) return false;
        ulong token = JsNative.Open(0, generation, null);
        if (token == 0) return false;
        var request = new JsRequest(JsOperation.Release) { Reference = id };
        JsNative.Execute(token, ref request);
        return true;
    }

    internal async Task PostAsync(Action<JsContext> action)
    {
        while (!Closed.IsCancellationRequested)
        {
            try
            {
                await dispatcher.InvokeAsync(host =>
                {
                    if (host.Generation == generation && !Closed.IsCancellationRequested)
                        action(host.Js);
                }, Closed).ConfigureAwait(false);
                return;
            }
            catch (SkathiException error) when (error.Status == SkathiStatus.QueueFull)
            {
                await Task.Delay(4, Closed).ConfigureAwait(false);
            }
        }
    }
}
