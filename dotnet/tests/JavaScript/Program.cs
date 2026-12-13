using Skathi;

var builder = SkathiApplication.CreateBuilder(args);
var example = new Example();
if (!SkathiApplication.IsDev)
    builder.Skathi.PayloadFile(args.Length > 0 ? args[0] : Path.Combine(AppContext.BaseDirectory, "app.skpk"));
builder.Skathi.Module<Arithmetic>().EnableJavaScriptModules().Setup(example.Setup).OnReload(example.Setup)
    .Visible(false).Activate(false);
int code = await builder.Build().RunAsync();
if (code != 42) return 1;
await example.CheckShutdownAsync();
Console.WriteLine("Live JavaScript bindings passed");
return 0;

[SkathiModule("arithmetic")]
internal sealed partial class Arithmetic
{
    [SkathiFunction]
    public static int Twice(int value) => value * 2;
}

internal sealed class Counter(int value) : IDisposable
{
    internal static int Releases;
    internal int Value { get; set; } = value;
    public void Dispose() => Interlocked.Increment(ref Releases);
}

internal sealed class Example
{
    private JsReference? previous;
    private Task<int>? pending;
    private CancellationToken lifetime;
    private int pages;

    internal void Setup(SkathiHostContext host)
    {
        var js = host.Js;
        if (previous is not null)
        {
            Check(lifetime.IsCancellationRequested, "old page lifetime");
            try
            {
                js.Restore(previous);
                throw new Exception("old reference remained accessible");
            }
            catch (InvalidOperationException) { }
            previous.Dispose();
            Check(js.Statistics is { References: 0, Bindings: 0, ExternalBuffers: 0 }, "old registrations");
        }
        pages++;
        lifetime = js.Lifetime;
        var values = js.CreateArray(4);
        js.Set(values, 0, js.Null);
        js.Set(values, 1, js.Undefined);
        js.Set(values, 2, js.Boolean(true));
        js.Set(values, 3, js.Number(42.5));
        Check(js.Kind(js.Get(values, 0)) == JsKind.Null && js.Kind(js.Get(values, 1)) == JsKind.Undefined &&
            js.GetBoolean(js.Get(values, 2)) && js.GetNumber(js.Get(values, 3)) == 42.5, "local values");
        var tools = js.CreateObject();
        var dispatcher = host.Dispatcher;
        var saved = js.Retain(tools);
        previous = saved;
        js.SetFunction(tools, "sum", (int a, int b) => checked(a + b));
        js.SetFunction(tools, "failure", static () => Fail());
        js.SetFunction(tools, "pages", () => pages);
        js.SetFunction(tools, "invoke", 1, static call =>
            call.Js.Call(call.Arguments[0], call.This, call.Js.Number(20), call.Js.Number(22)));
        js.SetFunction(tools, "dispatch", 1, call => call.Js.Promise(DispatchAsync(dispatcher, saved,
            call.Js.Retain(call.Arguments[0]), tools)));
        js.SetFunction(tools, "throwingGetter", 1, ProbeGetter);
        js.SetFunction(tools, "constructor", 1, static call =>
            call.Js.Construct(call.Arguments[0], call.Js.Number(18)));
        var first = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        js.SetFunction(tools, "release", first.TrySetResult);
        js.SetAsyncFunction(tools, "delay", async (int value, CancellationToken token) =>
        {
            if (value == 1) await first.Task.WaitAsync(token);
            else await Task.Delay(1, token);
            return value;
        });
        js.SetAsyncFunction(tools, "ready", static (int value, CancellationToken token) =>
            Task.FromResult(value + 1));
        js.SetValueTaskFunction(tools, "later", static async (int value, CancellationToken token) =>
        {
            await Task.Delay(1, token);
            return value + 1;
        });
        js.SetValueTaskFunction(tools, "immediate", static (int value, CancellationToken token) =>
            ValueTask.FromResult(value + 1));
        js.SetAsyncFunction(tools, "reject", static (int value, CancellationToken token) =>
            Task.FromException<int>(new InvalidOperationException("managed fault")));
        js.SetAsyncFunction<int, int>(tools, "throw", static (value, token) =>
            throw new InvalidOperationException("managed fault"));
        js.SetFunction(tools, "roundtrip", 1, static call =>
            call.Js.Promise(call.Js.AwaitAsync<int>(call.Arguments[0])));
        js.SetFunction(tools, "rejection", 1, static call =>
            call.Js.Promise(RejectionAsync(call.Js.AwaitAsync<int>(call.Arguments[0]))));
        JsReference? canceled = null;
        js.SetFunction(tools, "cancelDecode", 1, call =>
        {
            var source = new CancellationTokenSource();
            return call.Js.Promise(call.Js.AwaitAsync(call.Arguments[0], (context, value) =>
            {
                canceled = context.Retain(value);
                using (source) source.Cancel();
                return canceled;
            }, source.Token));
        });
        js.SetFunction(tools, "released", 0, call =>
        {
            if (canceled is null) throw new Exception("Decoder did not run.");
            try { call.Js.Restore(canceled); }
            catch (ObjectDisposedException) { return call.Js.Boolean(true); }
            return call.Js.Boolean(false);
        });
        js.SetFunction(tools, "expose", 1, static call =>
        {
            call.Js.Expose(call.Argument<string>(0), call.Js.Number(42));
            return call.Js.Undefined;
        });
        js.SetFunction(tools, "waitForever", 1, call =>
        {
            pending = call.Js.AwaitAsync<int>(call.Arguments[0]);
            return call.Js.Promise(pending);
        });
        js.SetFunction(tools, "collect", 0, static call =>
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
            call.Js.Collect();
            return call.Js.Number(Counter.Releases);
        });
        js.SetFunction(tools, "register", 0, static call =>
        {
            call.Js.SetFunction(call.This, "temporary", static () => 42);
            return call.Js.Undefined;
        });
        js.SetFunction(tools, "bindings", 0, static call => call.Js.Number(call.Js.Statistics.Bindings));
        js.SetFunction(tools, "views", 1, TestView);
        js.SetFunction(tools, "detach", 1, static call =>
        {
            call.Js.Detach(call.Arguments[0]);
            return call.Js.Undefined;
        });
        var native = js.CreateExternalBuffer(8);
        js.UseBytes(native, static (bytes, kind, offset) => bytes[2] = 17);
        js.Set(tools, "native", native);
        js.Set(tools, "copy", js.CopyBytes([3, 5, 7]));
        js.Set(tools, "empty", js.CopyBytes([]));
        js.Set(tools, "releaseOnReload", js.CreateExternalBuffer(64));
        var counter = js.CreateClass("Counter", 1, static call =>
        {
            int value = call.Argument<int>(0);
            return value < 0 ? throw new ArgumentOutOfRangeException(nameof(value)) : new Counter(value);
        });
        counter.Method("add", 1, static (instance, call) => call.Js.Number(instance.Value += call.Argument<int>(0)));
        counter.Property("value", static c => c.Value, static (c, value) => c.Value = value);
        counter.CloseMethod();
        host.Expose("Counter", counter.Constructor);

        js.ProvideModule("managed:shared", "export let count = 40; export function increment() { count++; }");
        js.ProvideModule("managed:entry", """
            import { count, increment } from "managed:shared";
            export const latest = await import("managed:shared");
            export { count, increment };
            """);
        js.ProvideModule("managed:throws", "throw new Error('module failure');");
        js.ProvideModule("managed:missing", "import 'managed:not-supplied';");
        js.ProvideModule("managed:forbidden", """
            for (const key of ["native:arithmetic", "skathi:app", "sk://dev/1/loader", "sk://app.prod.js", "file:///missing.js"]) {
                let denied = false;
                try { await import(key); } catch { denied = true; }
                if (!denied) throw new Error("Uncontrolled module import " + key);
            }
            export const count = 42;
            """);
        js.ProvideModule("managed:old", "export default 0;");
        js.ForgetModule("managed:old");
        js.ProvideModule("managed:old", "export const count = 42;");
        ReadOnlySpan<string> invalid = ["native:x", "skathi:app", "managed:../outside", "managed:entry"];
        foreach (string key in invalid)
        {
            try
            {
                js.ProvideModule(key, "export default false;");
                throw new Exception("Accepted reserved or duplicate module " + key);
            }
            catch (InvalidOperationException) { }
        }
        js.SetFunction(tools, "import", 1, static call => call.Js.ImportModule(call.Argument<string>(0)));
        js.SetFunction(tools, "load", 1, static call => call.Js.LoadModule(call.Argument<string>(0)));
        js.SetFunction(tools, "namespace", 0, static call => call.Js.ModuleNamespace("managed:shared"));
        js.SetFunction(tools, "unicode", static (string s) => s);
        host.Expose("tools", tools);
        Console.WriteLine($"JavaScript page {pages} installed");
    }

    private static int Fail() => throw new InvalidOperationException("managed exception");

    private static JsValue ProbeGetter(JsCall call)
    {
        try
        {
            call.Js.Get(call.Arguments[0], "bad");
            throw new Exception("missing getter failure");
        }
        catch (JsException error)
        {
            Check(error.Message.Contains("getter failure") && error.JavaScriptStack.Length != 0, "getter error");
        }
        return call.Js.Get(call.Arguments[0], "good");
    }

    private static JsValue TestView(JsCall call)
    {
        var view = call.Arguments[0];
        call.Js.UseBytes(view, static (bytes, kind, offset) =>
        {
            if (bytes.IsEmpty)
            {
                Check(offset == 0, "empty or out-of-bounds view offset");
                return;
            }
            Check(kind == JsBufferKind.Uint8 && offset == 2 && bytes.Length == 3 && bytes[0] == 17 && bytes[1] == 20,
                "typed subarray");
            bytes[2] = 42;
        });
        Span<byte> copy = stackalloc byte[3];
        int length = call.Js.CopyBytesTo(view, copy);
        return call.Js.Number(length == 0 ? 0 : copy[2]);
    }

    private static async Task<int> DispatchAsync(ISkathiDispatcher dispatcher, JsReference tools,
        JsReference callback, JsValue expired)
    {
        await Task.Delay(10);
        int result = 0;
        await dispatcher.InvokeAsync(host =>
        {
            var js = host.Js;
            js.Collect();
            GC.Collect();
            var value = js.Restore(tools);
            Check(js.StrictEquals(value, js.Get(js.Global, "tools")), "page identity");
            try
            {
                js.Kind(expired);
                throw new Exception("a local escaped its callback");
            }
            catch (InvalidOperationException) { }
            result = (int)js.GetNumber(js.Call(js.Restore(callback), value, js.Get(value, "number")));
            callback.Dispose();
            callback.Dispose();
            try
            {
                js.Restore(callback);
                throw new Exception("reference restored after disposal");
            }
            catch (ObjectDisposedException) { }
        });
        return result;
    }

    private static async Task<bool> RejectionAsync(Task<int> task)
    {
        try { await task; }
        catch (JsException e) { return e.Message.Contains("page rejection") && e.JavaScriptStack.Length > 0; }
        return false;
    }

    internal async Task CheckShutdownAsync()
    {
        Check(pages == 3 && lifetime.IsCancellationRequested, "shutdown lifetime");
        Check(pending is not null, "pending promise");
        try { await pending!.WaitAsync(TimeSpan.FromSeconds(5)); }
        catch (OperationCanceledException) { }
        Check(pending!.IsCanceled, "pending work canceled");
        Check(Counter.Releases == pages * 2, "class instance ownership");
        previous?.Dispose();
    }

    private static void Check(bool success, string message)
    {
        if (!success) throw new Exception(message);
    }
}
