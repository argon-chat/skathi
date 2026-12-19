using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Skathi;

/// <summary>Outcome reported by the native engine.</summary>
public enum SkathiStatus
{
    /// <summary>The operation succeeded.</summary>
    Ok = 0,
    /// <summary>The engine rejected the supplied options.</summary>
    InvalidArgument = 1,
    /// <summary>The engine could not open or validate the payload.</summary>
    PayloadError = 2,
    /// <summary>Skathi already started in this process.</summary>
    AlreadyStarted = 3,
    /// <summary>Desktop launch completed without opening a new window.</summary>
    LaunchExit = 4,
    /// <summary>Startup failed before the application was ready.</summary>
    StartError = 5,
    /// <summary>The application stopped unexpectedly or exceeded its shutdown deadline.</summary>
    UncleanExit = 6,
    /// <summary>The native engine caught an internal panic.</summary>
    Panic = 7,
    /// <summary>The application has closed.</summary>
    Closed = 8,
    /// <summary>The VM dispatcher cannot accept more work until it drains.</summary>
    QueueFull = 9,
    /// <summary>A JavaScript operation threw on the current page.</summary>
    JavaScriptException = 10
}

/// <summary>A failure reported by Skathi. Setup failures retain the callback exception as the inner exception.</summary>
public sealed class SkathiException(SkathiStatus status, string message, Exception? inner = null)
    : Exception(message, inner)
{
    /// <summary>The native operation's status.</summary>
    public SkathiStatus Status { get; } = status;
}

internal sealed unsafe partial class Engine(ModuleSet? modules) : SafeHandleZeroOrMinusOneIsInvalid(true)
{
    internal const string Library = "libskathi_0";
    private Exception? setupError;

    static Engine()
    {
        if (SkathiApplication.IsDev)
            NativeLibrary.SetDllImportResolver(typeof(Engine).Assembly, static (name, assembly, searchPath) =>
                name == Library ? DevLibrary.Handle : 0);
    }

    private static class DevLibrary
    {
        internal static readonly nint Handle = NativeLibrary.Load(Path.Combine(AppContext.BaseDirectory, "dev",
            Library + (OperatingSystem.IsWindows() ? ".dll" : OperatingSystem.IsMacOS() ? ".dylib" : ".so")));
    }

    /// <inheritdoc cref="SkathiApplication.HostInfo"/>
    internal static string HostInfo()
    {
        using var report = HostInfoNative();
        if (report.Status != SkathiStatus.Ok)
            throw new SkathiException(report.Status, report.Message.Decode());
        return report.Message.Decode();
    }

    [StructLayout(LayoutKind.Sequential)]
    internal readonly struct Slice(byte* address, nuint size)
    {
        internal bool IsNull => data == null;
        private readonly byte* data = address;
        private readonly nuint length = size;

        /// <exception cref="OverflowException">The native buffer exceeds the maximum span length.</exception>
        internal ReadOnlySpan<byte> Bytes => new(data, checked((int)length));

        /// <exception cref="OverflowException">The native text exceeds the maximum span length.</exception>
        internal string Decode() => Encoding.UTF8.GetString(Bytes);
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct Report : IDisposable
    {
        public SkathiStatus Status;
        public int ExitCode;
        public Slice Message;

        public readonly void Dispose() => FreeResult(this);
    }

    [Flags]
    private enum Flags : uint
    {
        Hidden = 1,
        NoActivate = 2,
        DesktopLaunch = 4,
        EncryptStorage = 8,
        PlainStorage = 16
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Options
    {
        public Slice PayloadFile, PayloadBytes, DataDir, InspectorExe;
        public Slice* Args;
        public nuint ArgCount;
        public Flags Flags;
        public delegate* unmanaged[Cdecl]<nint, Context*, int> Setup;
        public delegate* unmanaged[Cdecl]<nint, void> Release;
        public nint User;
        public ModuleDescriptor* Modules;
        public nuint ModuleCount;
        public delegate* unmanaged[Cdecl]<nint, Context*, void> Frame;
        public delegate* unmanaged[Cdecl]<nint, Context*, void> Reload;
        public delegate* unmanaged[Cdecl]<nint, Context*, void> Shutdown;
        public delegate* unmanaged[Cdecl]<nint, void> ReleaseHooks;
        public nint HookUser;
        public Setting* Settings;
        public nuint SettingCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Context
    {
        public Slice StorageDir;
        public ulong Generation;
    }

    /// <exception cref="SkathiException">The engine exited before application boot completed.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks the readiness export.</exception>
    internal void WaitReady()
    {
        using var report = WaitReadyNative(this);
        if (report.Status != SkathiStatus.Ok)
            throw new SkathiException(report.Status, report.Message.Decode(), setupError);
    }

    /// <exception cref="SkathiException">The engine could not report its exit.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks the wait export.</exception>
    internal SkathiExit Wait()
    {
        using var report = WaitNative(this);
        var message = report.Message.Decode();
        if (setupError is { } error)
            throw new SkathiException(SkathiStatus.StartError, "A Skathi lifecycle callback failed.", error);
        if (report.Status is not (SkathiStatus.Ok or SkathiStatus.UncleanExit))
            throw new SkathiException(report.Status, message);
        return new SkathiExit(report.ExitCode, report.Status == SkathiStatus.Ok, message);
    }

    protected override bool ReleaseHandle()
    {
        Release(handle);
        return true;
    }

    [LibraryImport(Library, EntryPoint = "skathi_start")]
    private static partial Report StartNative(Options* options, out nint handle);

    [LibraryImport(Library, EntryPoint = "skathi_host_info")]
    private static partial Report HostInfoNative();

    [LibraryImport(Library, EntryPoint = "skathi_run_isolate_helper_if_requested")]
    private static partial void RunIsolateHelperNative();

    [LibraryImport(Library, EntryPoint = "skathi_run_inspector")]
    private static partial void RunInspectorNative();

    internal static void RunIsolateHelper()
    {
        RunIsolateHelperNative();
        if (Environment.GetCommandLineArgs() is [_, "--devtools", ..])
        {
            RunInspectorNative();
            Environment.Exit(0);
        }
    }

    [LibraryImport(Library, EntryPoint = "skathi_result_free")]
    private static partial void FreeResult(Report result);

    [LibraryImport(Library, EntryPoint = "skathi_wait_ready")]
    private static partial Report WaitReadyNative(Engine handle);

    [LibraryImport(Library, EntryPoint = "skathi_wait")]
    private static partial Report WaitNative(Engine handle);

    [LibraryImport(Library, EntryPoint = "skathi_show")]
    internal static partial int Show(Engine handle);

    [LibraryImport(Library, EntryPoint = "skathi_close")]
    internal static partial void RequestClose(Engine handle);

    [LibraryImport(Library, EntryPoint = "skathi_release")]
    private static partial void Release(nint handle);
}
