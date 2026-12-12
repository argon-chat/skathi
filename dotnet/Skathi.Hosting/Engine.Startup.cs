using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Skathi;

internal sealed unsafe partial class Engine
{
    private const int StackLimit = 1024;
    private IServiceProvider? setupServices;
    private Action<SkathiHostContext>? setup;

    /// <exception cref="PlatformNotSupportedException">The process is not Windows x64.</exception>
    /// <exception cref="DllNotFoundException">The engine or a dependency could not be loaded.</exception>
    /// <exception cref="TypeInitializationException">The dev engine could not be loaded.</exception>
    /// <exception cref="BadImageFormatException">The library is not a valid Windows x64 image.</exception>
    /// <exception cref="EntryPointNotFoundException">The library lacks a required export.</exception>
    /// <exception cref="OverflowException">The encoded options exceed the maximum buffer size.</exception>
    /// <exception cref="SkathiException">The engine rejected the options, payload or startup request.</exception>
    internal SkathiExit? Start(SkathiBuilder builder, IServiceProvider services)
    {
        if (!OperatingSystem.IsWindows() || RuntimeInformation.ProcessArchitecture != Architecture.X64)
            throw new PlatformNotSupportedException("The Skathi engine requires a Windows x64 process.");

        ReadOnlySpan<string> args = builder.UseDesktopLaunch ? default : builder.Arguments.Span;
        byte* storage = stackalloc byte[StackLimit];
        var buffer = new Buffer(storage, StackLimit);
        try
        {
            return Start(builder, services, args, ref buffer);
        }
        finally
        {
            buffer.Dispose();
        }
    }

    private SkathiExit? Start(SkathiBuilder builder, IServiceProvider services, ReadOnlySpan<string> args,
        ref Buffer writer)
    {
        var argv = writer.Allocate<Slice>(args.Length);
        for (int i = 0; i < args.Length; i++)
            argv[i] = writer.Write(args[i]);

        var payload = SkathiApplication.IsDev ? default : builder.Payload.Span;
        fixed (byte* bytes = payload)
        {
            var options = new Options
            {
                PayloadFile = SkathiApplication.IsDev ? default : writer.Write(builder.PayloadPath),
                PayloadBytes = new Slice(bytes, (nuint)payload.Length),
                DataDir = writer.Write(builder.DataDirectory),
                InspectorExe = writer.Write(builder.InspectorPath ?? (SkathiApplication.IsDev
                    ? Environment.GetEnvironmentVariable("SK_DOTNET_INSPECTOR") : null)),
                Args = argv,
                ArgCount = (nuint)args.Length,
                Flags = GetFlags(builder)
            };
            if (modules is not null)
                WriteModules(modules, ref options, ref writer);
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
