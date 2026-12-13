using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Skathi;

using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(30));
CheckBufferAccess();
using var frames = new Frames();
var builder = SkathiApplication.CreateBuilder();
builder.Services.AddSingleton(frames);
args[0] = Path.GetFullPath(args[0]);
builder.Skathi.Activate(false).PayloadFile(args[0]).Args(args.AsMemory()).AllowFsRead(args[0]).Module<Buffers>()
    .Setup(context => frames.Layer = context.OpenLayer("selection"));
await using var app = builder.Build();
var host = app.Skathi;
await app.StartAsync(timeout.Token);
await app.WaitForShutdownAsync(timeout.Token);
var exit = await host.Completion;
if (exit is not { Clean: true, ExitCode: 42 })
    throw new InvalidOperationException($"Failed buffer and rendering tests ({exit.ExitCode}). {exit.Summary}");
Console.WriteLine("Buffer host returned");

static void CheckBufferAccess()
{
    using var empty = NativeBuffer.Allocate(0);
    Expect<ArgumentOutOfRangeException>(static () => NativeBuffer.Allocate(-1));
    Expect<ArgumentNullException>(() => empty.Access(null!));
    Expect<OperationCanceledException>(() => empty.Access(static bytes => throw new OperationCanceledException()));
    empty.Access(bytes =>
    {
        if (!bytes.IsEmpty) throw new InvalidOperationException("Expected an empty span.");
        Expect<InvalidOperationException>(() => empty.Access(static nested => nested.Clear()));
    });

    using var owned = NativeBuffer.Allocate(32);
    owned.Access(bytes =>
    {
        owned.Dispose();
        bytes.Fill(123);
        if (bytes[^1] != 123) throw new InvalidOperationException("Disposal invalidated an active span.");
    });
    Expect<ObjectDisposedException>(() => owned.Access(static bytes => bytes.Clear()));
    owned.Dispose();
}

static void Expect<T>(Action action) where T : Exception
{
    try { action(); }
    catch (T) { return; }
    throw new InvalidOperationException($"Expected {typeof(T).Name}.");
}

internal sealed class Frames : IDisposable
{
    internal SkathiLayer? Layer { get; set; }
    internal SkathiSurface? Surface { get; set; }
    internal ulong Instance { get; set; }

    public void Dispose()
    {
        Layer?.Dispose();
        Surface?.Dispose();
    }
}

[SkathiModule("buffers")]
[SkathiEvent<NativeBuffer>("bytes")]
internal sealed partial class Buffers(ISkathiHandle host, Frames frames)
{
    private NativeBuffer? previous;
    private readonly TaskCompletionSource cancelled = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private int page;
    private ulong oldLayer;

    [SkathiFunction]
    public int Page()
    {
        oldLayer = frames.Instance;
        frames.Instance = 0;
        return ++page;
    }

    [SkathiTask]
    public async Task AcrossReload(NativeBuffer buffer, CancellationToken token)
    {
        try { await Task.Delay(Timeout.Infinite, token); }
        catch (OperationCanceledException)
        {
            try { buffer.Access(static bytes => bytes.Clear()); }
            catch (ObjectDisposedException) { cancelled.TrySetResult(); }
        }
    }

    [SkathiTask]
    public Task CheckReload() => cancelled.Task.WaitAsync(TimeSpan.FromSeconds(5));

    [SkathiFunction]
    public int Edit(NativeBuffer buffer)
    {
        previous = buffer;
        int length = 0;
        buffer.Access(bytes =>
        {
            length = bytes.Length;
            if (length != 0) bytes[0] = 23;
        });
        return length;
    }

    [SkathiFunction]
    public bool Expired()
    {
        if (previous is null) throw new InvalidOperationException("No buffer received.");
        try { previous.Access(static bytes => bytes.Clear()); }
        catch (ObjectDisposedException) { return true; }
        return false;
    }

    [SkathiTask]
    public async Task EditLater(NativeBuffer buffer, int outcome, CancellationToken token)
    {
        previous = buffer;
        await Task.Delay(20, token);
        buffer.Access(static bytes => bytes[0]++);
        if (outcome == 1) throw new InvalidOperationException("Failed after write.");
        if (outcome == 2) throw new OperationCanceledException();
    }

    [SkathiFunction]
    public static string FileName(HostFile file) => Path.GetFileName(file.Path);

    [SkathiFunction]
    public static byte[] Copy(byte[] bytes)
    {
        bytes[0]++;
        return bytes;
    }

    [SkathiFunction]
    public NativeBuffer Create(int length)
    {
        var buffer = NativeBuffer.Allocate(length);
        buffer.Access(static bytes =>
        {
            if (bytes.Length != 0) bytes[^1] = 71;
        });
        previous = buffer;
        return buffer;
    }

    [SkathiTask]
    public async Task Send(CancellationToken token)
    {
        await host.Ready.WaitAsync(token);
        using var buffer = Create(64);
        if (!host.EmitTo("buffers", "bytes", buffer) || !Expired())
            throw new InvalidOperationException("Failed to transfer an owned buffer.");
        buffer.Dispose();
        buffer.Dispose();
    }

    [SkathiTask]
    public async Task Place(int width, CancellationToken token)
    {
        await host.Ready.WaitAsync(token);
        var layer = frames.Layer ?? throw new InvalidOperationException("Missing layer subscription.");
        for (int attempt = 0; attempt < 400; attempt++)
        {
            while (layer.TryRead(out var change))
            {
                if (change.Instance == oldLayer) continue;
                if (width == 0 && change.State == SkathiLayerState.Removed && frames.Instance == change.Instance)
                {
                    var surface = frames.Surface!;
                    for (int wait = 0; wait < 200; wait++)
                    {
                        if (surface.Info is { Shown: > 0, Completed: > 0 })
                        {
                            surface.Clear();
                            return;
                        }
                        await Task.Delay(10, token);
                    }
                    throw new TimeoutException("Missing paint or frame completion feedback.");
                }
                if (change.State != SkathiLayerState.Placed || width == 0 ||
                    Math.Abs(change.Bounds.Width - width * change.Scale) > 1) continue;
                if (frames.Instance != 0 && frames.Instance != change.Instance)
                    throw new InvalidOperationException("Resize replaced the layer.");
                if (frames.Instance == 0)
                {
                    frames.Instance = change.Instance;
                    frames.Surface ??= host.OpenSurface("video");
                    await Task.Run(() => Submit(frames.Surface), token);
                }
                return;
            }
            await Task.Delay(10, token);
        }
        throw new TimeoutException($"Missing layer placement for width {width}.");
    }

    private static void Submit(SkathiSurface surface)
    {
        if ((surface.Capabilities & SkathiSurfaceCapabilities.Bgra) == 0)
            throw new InvalidOperationException("CPU presentation is unavailable.");
        Span<byte> pixels = stackalloc byte[48];
        pixels.Fill(0xff);
        try
        {
            surface.PresentBgra(pixels[..4], 3, 3, 16);
            throw new InvalidOperationException("Accepted a short row.");
        }
        catch (SkathiException error) when (error.Status == SkathiStatus.InvalidArgument) { }
        try
        {
            surface.PresentShared(new SkathiTexture(SkathiSurfaceCapabilities.None, 0));
            throw new InvalidOperationException("Accepted an invalid texture.");
        }
        catch (SkathiException error) when (error.Status == SkathiStatus.InvalidArgument) { }
        for (int i = 0; i < 10; i++) surface.PresentBgra(pixels, 3, 3, 16);
        pixels.Clear();
        if (surface.Info.Presented < 10) throw new InvalidOperationException("Missing frame submissions.");
    }
}
