using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;

namespace Skathi;

internal sealed unsafe partial class Engine
{
    private const int StackLimit = 1024;
    private IServiceProvider? setupServices;
    private Action<SkathiHostContext>? setup;

    /// <exception cref="PlatformNotSupportedException">The process is not Windows x64.</exception>
    /// <exception cref="DllNotFoundException">The engine or a dependency could not be loaded.</exception>
    /// <exception cref="BadImageFormatException">The library is not a valid Windows x64 image.</exception>
    /// <exception cref="EntryPointNotFoundException">The library lacks a required export.</exception>
    /// <exception cref="OverflowException">The encoded options exceed the maximum buffer size.</exception>
    /// <exception cref="SkathiException">The engine rejected the options, payload or startup request.</exception>
    internal SkathiExit? Start(SkathiBuilder builder, IServiceProvider services)
    {
        if (!OperatingSystem.IsWindows() || RuntimeInformation.ProcessArchitecture != Architecture.X64)
            throw new PlatformNotSupportedException("The Skathi engine requires a Windows x64 process.");

        ReadOnlySpan<string> args = builder.UseDesktopLaunch ? default : builder.Arguments.Span;
        int size = BufferSize(builder, args);
        if (size <= StackLimit)
        {
            byte* buffer = stackalloc byte[size];
            return Start(builder, services, args, buffer, size);
        }

        var allocation = (byte*)NativeMemory.Alloc((nuint)size);
        try
        {
            return Start(builder, services, args, allocation, size);
        }
        finally
        {
            NativeMemory.Free(allocation);
        }
    }

    /// <exception cref="OverflowException">The descriptors and UTF-8 data exceed the maximum span length.</exception>
    private static int BufferSize(SkathiBuilder builder, ReadOnlySpan<string> args)
    {
        checked
        {
            int size = args.Length * sizeof(Slice)
                + Encoding.UTF8.GetByteCount(builder.PayloadPath.AsSpan())
                + Encoding.UTF8.GetByteCount(builder.DataDirectory.AsSpan())
                + Encoding.UTF8.GetByteCount(builder.InspectorPath.AsSpan());
            foreach (string arg in args)
                size += Encoding.UTF8.GetByteCount(arg.AsSpan());
            return size;
        }
    }

    private ref struct Utf8Writer(byte* next, int remaining)
    {
        /// <exception cref="ArgumentException">The source text grew after measuring the buffer.</exception>
        public Slice Write(string? text)
        {
            if (string.IsNullOrEmpty(text))
                return default;

            int length = Encoding.UTF8.GetBytes(text.AsSpan(), new Span<byte>(next, remaining));
            var slice = new Slice(next, (nuint)length);
            next += length;
            remaining -= length;
            return slice;
        }
    }

    private SkathiExit? Start(SkathiBuilder builder, IServiceProvider services, ReadOnlySpan<string> args,
        byte* buffer, int size)
    {
        // The engine copies the argument descriptors and their UTF-8 data before returning.
        var argv = (Slice*)buffer;
        var writer = new Utf8Writer(buffer + args.Length * sizeof(Slice), size - args.Length * sizeof(Slice));
        for (int i = 0; i < args.Length; i++)
            argv[i] = writer.Write(args[i]);

        var payload = builder.Payload.Span;
        fixed (byte* bytes = payload)
        {
            var options = new Options
            {
                PayloadFile = writer.Write(builder.PayloadPath),
                PayloadBytes = new Slice(bytes, (nuint)payload.Length),
                DataDir = writer.Write(builder.DataDirectory),
                InspectorExe = writer.Write(builder.InspectorPath),
                Args = argv,
                ArgCount = (nuint)args.Length,
                Flags = GetFlags(builder)
            };
            if (builder.OnSetup is { } callback)
            {
                setup = callback;
                setupServices = services;
                options.Setup = &Setup;
                options.Release = &ReleaseRegistration;
                options.User = GCHandle<Engine>.ToIntPtr(new GCHandle<Engine>(this));
            }

            using var report = Launch(&options);
            if (report.Status == SkathiStatus.LaunchExit)
                return new SkathiExit(report.ExitCode, true, report.Message.Decode(), LaunchExit: true);
            if (report.Status != SkathiStatus.Ok)
                throw new SkathiException(report.Status, report.Message.Decode());
            return null;
        }
    }

    private static Flags GetFlags(SkathiBuilder builder)
    {
        Flags flags = 0;
        if (!builder.IsVisible) flags |= Flags.Hidden;
        if (!builder.ShouldActivate) flags |= Flags.NoActivate;
        if (builder.UseDesktopLaunch) flags |= Flags.DesktopLaunch;
        if (builder.Encrypted is bool encrypted)
            flags |= encrypted ? Flags.EncryptStorage : Flags.PlainStorage;
        return flags;
    }

    private Report Launch(Options* options)
    {
        Report report;
        nint native;
        try
        {
            report = StartNative(options, out native);
        }
        catch
        {
            // Once the call enters the engine it releases the registration even on failure.
            if (options->User != 0)
                GCHandle<Engine>.FromIntPtr(options->User).Dispose();
            throw;
        }
        SetHandle(native);
        return report;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int Setup(nint user, Context* context)
    {
        var engine = GCHandle<Engine>.FromIntPtr(user).Target!;
        try
        {
            var dir = context->StorageDir.Decode();
            engine.setup!(new SkathiHostContext(engine.setupServices!, dir.Length == 0 ? null : dir));
            return 0;
        }
        catch (Exception error)
        {
            engine.setupError = error;
            return 1;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void ReleaseRegistration(nint user)
    {
        using var registration = GCHandle<Engine>.FromIntPtr(user);
        var engine = registration.Target!;
        engine.setup = null;
        engine.setupServices = null;
    }
}
