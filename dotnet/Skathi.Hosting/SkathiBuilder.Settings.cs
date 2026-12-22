namespace Skathi;

/// <summary>A positional process argument, matched literally or as a whole-string regular expression.</summary>
public readonly record struct SkathiProcessArgument(string Value, bool Pattern = false);

/// <summary>Protected USB interface classes the host explicitly allows.</summary>
[Flags]
public enum SkathiUsbClass : uint
{
    /// <summary>No protected classes.</summary>
    None = 0,
    /// <summary>Audio.</summary>
    Audio = 1,
    /// <summary>Communications and CDC data.</summary>
    Cdc = 2,
    /// <summary>Device firmware updates.</summary>
    Dfu = 4,
    /// <summary>Human interface devices.</summary>
    Hid = 8,
    /// <summary>Mass storage.</summary>
    MassStorage = 16,
    /// <summary>Printers.</summary>
    Printer = 32,
    /// <summary>Smart cards.</summary>
    SmartCard = 64,
    /// <summary>Video.</summary>
    Video = 128,
    /// <summary>Wireless controllers.</summary>
    Wireless = 256
}

/// <summary>USB device filters. An omitted product matches all products of the vendor.</summary>
public readonly record struct SkathiDevice(ushort VendorId, ushort? ProductId = null, string? SerialNumber = null,
    byte? Interface = null, ushort? UsagePage = null, ushort? Usage = null, ReadOnlyMemory<byte>? Interfaces = null,
    SkathiUsbClass ProtectedClasses = SkathiUsbClass.None);

/// <summary>The source of frame drawables on macOS.</summary>
public enum SkathiMetalFrameSource
{
    /// <summary>Choose automatically.</summary>
    Auto,
    /// <summary>Use CAMetalDisplayLink.</summary>
    DisplayLink,
    /// <summary>Use nextDrawable.</summary>
    NextDrawable
}

public sealed partial class SkathiBuilder
{
    internal enum SettingKind : uint
    {
        InstanceId = 1, DesktopId, Backdrop, TextRendering, ExactFeedback, AppMenu, MetalSource, RequireFeature,
        Read, Write, Tcp, Serial, Ffi, FfiAddress, Process, Media, SerialUsb, Hid, Usb, ManagedModules
    }

    internal readonly record struct Setting(SettingKind Kind, uint Flags, string? Name, string? Value,
        ReadOnlyMemory<SkathiProcessArgument> Arguments, SkathiDevice? Device);

    internal List<Setting>? Settings { get; private set; }

    private SkathiBuilder Set(SettingKind kind, string? value = null, string? name = null, uint flags = 0,
        ReadOnlyMemory<SkathiProcessArgument> arguments = default, SkathiDevice? device = null)
    {
        if (started) throw new InvalidOperationException("Configure the host before starting Skathi.");
        if (kind is SettingKind.Process or SettingKind.Ffi) SkathiModuleBuilder.CheckName(name!);
        if (kind is SettingKind.InstanceId or SettingKind.DesktopId or SettingKind.Backdrop or SettingKind.TextRendering
            or SettingKind.RequireFeature or SettingKind.Read or SettingKind.Write or SettingKind.Tcp or SettingKind.Serial
            or SettingKind.Ffi or SettingKind.Process or SettingKind.Media)
            SkathiModuleBuilder.CheckName(value!);
        if (device is { } filter)
        {
            if (filter.SerialNumber is { } serial && (serial.Length == 0 || serial.Contains('\0')))
                throw new ArgumentException("Supply a nonempty serial number without NUL characters or omit it.", nameof(device));
            if (filter.Usage.HasValue && !filter.UsagePage.HasValue
                || kind != SettingKind.Hid && filter.UsagePage.HasValue
                || kind == SettingKind.Usb && filter.Interface.HasValue
                || kind != SettingKind.Usb && (filter.Interfaces.HasValue || filter.ProtectedClasses != 0)
                || (uint)filter.ProtectedClasses >= 512)
                throw new ArgumentException("Use only filters supported by this device type.", nameof(device));
        }
        (Settings ??= new()).Add(new Setting(kind, flags, name, value, arguments, device));
        return this;
    }

    /// <summary>Overrides the desktop single-instance identifier.</summary>
    /// <exception cref="ArgumentNullException">A required argument is null.</exception>
    /// <exception cref="ArgumentException">A required value is blank or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder OverrideInstanceId(string id) =>
        Set(SettingKind.InstanceId, value: id);

    /// <summary>Sets the Linux desktop entry and Wayland application identifier.</summary>
    /// <exception cref="ArgumentNullException">A required argument is null.</exception>
    /// <exception cref="ArgumentException">A required value is blank or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder DesktopId(string id) =>
        Set(SettingKind.DesktopId, value: id);

    /// <summary>Overrides the window backdrop with a Skathi backdrop name.</summary>
    /// <exception cref="ArgumentNullException">A required argument is null.</exception>
    /// <exception cref="ArgumentException">A required value is blank or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder Backdrop(string name) =>
        Set(SettingKind.Backdrop, value: name);

    /// <summary>Selects platform-optimized text rendering or Skathi's default rendering.</summary>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder TextRendering(bool optimized) =>
        Set(SettingKind.TextRendering, value: optimized ? "optimized" : "skathi-mode");

    /// <summary>Reads frame feedback on Windows after each refresh is composed, so more frame times are exact but every present is shown one refresh later.</summary>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder ExactFrameFeedback(bool enabled = true) =>
        Set(SettingKind.ExactFeedback, flags: enabled ? 1u : 0);

    /// <summary>Controls the macOS application menu.</summary>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AppMenu(bool enabled = true) =>
        Set(SettingKind.AppMenu, flags: enabled ? 1u : 0);

    /// <summary>Grants read access to a path and its descendants.</summary>
    /// <exception cref="ArgumentNullException">A required argument is null.</exception>
    /// <exception cref="ArgumentException">A required value is blank or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowFsRead(string path) =>
        Set(SettingKind.Read, value: path);

    /// <summary>Grants read and write access to a path and its descendants.</summary>
    /// <exception cref="ArgumentNullException">A required argument is null.</exception>
    /// <exception cref="ArgumentException">A required value is blank or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowFsWrite(string path) =>
        Set(SettingKind.Write, value: path);

    /// <summary>Allows TCP connections to a host and port rule such as localhost:443.</summary>
    /// <exception cref="ArgumentNullException">A required argument is null.</exception>
    /// <exception cref="ArgumentException">A required value is blank or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowNetwork(string destination) =>
        Set(SettingKind.Tcp, value: destination);

    /// <summary>Allows a named serial port or port pattern.</summary>
    /// <exception cref="ArgumentNullException">A required argument is null.</exception>
    /// <exception cref="ArgumentException">A required value is blank or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowSerial(string port) =>
        Set(SettingKind.Serial, value: port);

    /// <summary>Allows a named library at the given path.</summary>
    /// <exception cref="ArgumentNullException">A required argument is null.</exception>
    /// <exception cref="ArgumentException">A required value is blank or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowFfi(string name, string path) =>
        Set(SettingKind.Ffi, name: name, value: path);

    /// <summary>Allows constructing a native pointer from an address.</summary>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowFfiAddress(bool enabled = true) =>
        Set(SettingKind.FfiAddress, flags: enabled ? 1u : 0);

    /// <summary>Allows the named program to receive unrestricted arguments.</summary>
    /// <exception cref="ArgumentNullException">A required argument is null.</exception>
    /// <exception cref="ArgumentException">A required value is blank or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowProcessWithAnyArguments(string name, string path) =>
        Set(SettingKind.Process, name: name, value: path, flags: 1);

    /// <summary>Allows serial ports matching the supplied USB identifiers.</summary>
    /// <exception cref="ArgumentException">The rule mixes unsupported filters or the serial number is empty or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowSerialUsb(SkathiDevice device) =>
        Set(SettingKind.SerialUsb, device: device);

    /// <summary>Allows HID collections matching the supplied device and usage filters.</summary>
    /// <exception cref="ArgumentException">The rule mixes unsupported filters or the serial number is empty or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowHid(SkathiDevice device) =>
        Set(SettingKind.Hid, device: device);

    /// <summary>Allows claims on matching USB devices subject to the supplied interface restrictions.</summary>
    /// <exception cref="ArgumentException">The rule mixes unsupported filters or the serial number is empty or contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowUsb(SkathiDevice device) =>
        Set(SettingKind.Usb, device: device);

    /// <summary>Allows the named program with no arguments by default. Keep rules unchanged until startup.</summary>
    /// <exception cref="ArgumentNullException">The name or path is null.</exception>
    /// <exception cref="ArgumentException">A name or path is blank, an argument is null or a value contains a NUL.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowProcess(string name, string path, ReadOnlyMemory<SkathiProcessArgument> arguments = default)
    {
        foreach (var argument in arguments.Span)
            if (argument.Value is null || argument.Value.Contains('\0'))
                throw new ArgumentException("Supply an argument without NUL characters.", nameof(arguments));
        return Set(SettingKind.Process, path, name, arguments: arguments);
    }

    /// <summary>Grants camera or microphone access in engines without permission dialogs.</summary>
    /// <exception cref="ArgumentException">The name is neither camera nor microphone.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder AllowMedia(string name) =>
        name is "camera" or "microphone" ? Set(SettingKind.Media, name)
            : throw new ArgumentException("Use camera or microphone.", nameof(name));

    /// <summary>Selects the frame source for macOS Metal windows.</summary>
    /// <exception cref="ArgumentOutOfRangeException">The frame source is unknown.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder MetalFrameSource(SkathiMetalFrameSource source) =>
        source is >= SkathiMetalFrameSource.Auto and <= SkathiMetalFrameSource.NextDrawable
            ? Set(SettingKind.MetalSource, flags: (uint)source)
            : throw new ArgumentOutOfRangeException(nameof(source));

    /// <summary>Checks an optional service in the selected engine before starting the host.</summary>
    /// <exception cref="ArgumentNullException">The name is null.</exception>
    /// <exception cref="ArgumentException">The name is blank or contains a NUL.</exception>
    /// <exception cref="DllNotFoundException">The engine or a dependency is unavailable.</exception>
    /// <exception cref="BadImageFormatException">The engine architecture differs from this process.</exception>
    /// <exception cref="TypeInitializationException">The dev engine could not be loaded.</exception>
    /// <exception cref="EntryPointNotFoundException">The engine lacks the feature query.</exception>
    /// <exception cref="OverflowException">The feature name exceeds the native buffer limit.</exception>
    public static bool HasFeature(string name)
    {
        SkathiModuleBuilder.CheckName(name);
        return Engine.HasFeature(name);
    }

    /// <summary>Requires an engine service during host configuration.</summary>
    /// <inheritdoc cref="HasFeature" path="/exception"/>
    /// <exception cref="NotSupportedException">The selected engine does not provide this feature.</exception>
    /// <exception cref="InvalidOperationException">The engine has already started.</exception>
    public SkathiBuilder RequireFeature(string name)
    {
        if (!HasFeature(name))
            throw new NotSupportedException($"Use a Skathi engine with the '{name}' feature enabled.");
        return Set(SettingKind.RequireFeature, name);
    }
}
