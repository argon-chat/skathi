using System.Runtime.InteropServices;

namespace Skathi;

internal sealed unsafe partial class Engine
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Setting
    {
        public uint Kind, Flags;
        public Slice Name, Value;
        public void* Extra;
        public nuint Count;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ArgumentRule
    {
        public Slice Value;
        public uint Pattern;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Device
    {
        public ushort VendorId, ProductId, UsagePage, Usage;
        public uint Flags, Interface, ProtectedClasses;
        public Slice Serial, Interfaces;
    }

    private static void WriteSettings(SkathiBuilder builder, ref Options options, ref Buffer writer)
    {
        if (builder.Settings is not { Count: > 0 } settings) return;
        var target = writer.Allocate<Setting>(settings.Count);
        options.Settings = target;
        options.SettingCount = (nuint)settings.Count;
        foreach (var item in settings)
        {
            *target = new Setting
            {
                Kind = (uint)item.Kind,
                Flags = item.Flags,
                Name = writer.Write(item.Name),
                Value = writer.Write(item.Value)
            };
            if (item.Device is { } device)
            {
                var filter = writer.Allocate<Device>(1);
                *filter = new Device
                {
                    VendorId = device.VendorId,
                    ProductId = device.ProductId.GetValueOrDefault(),
                    UsagePage = device.UsagePage.GetValueOrDefault(),
                    Usage = device.Usage.GetValueOrDefault(),
                    Flags = (device.ProductId.HasValue ? 1u : 0) | (device.Interface.HasValue ? 2u : 0)
                        | (device.UsagePage.HasValue ? 4u : 0) | (device.Usage.HasValue ? 8u : 0)
                        | (device.Interfaces.HasValue ? 16u : 0),
                    Interface = device.Interface.GetValueOrDefault(),
                    ProtectedClasses = (uint)device.ProtectedClasses,
                    Serial = writer.Write(device.SerialNumber),
                    Interfaces = writer.Write(device.Interfaces.GetValueOrDefault().Span)
                };
                target->Extra = filter;
                target->Count = 1;
            }
            else if (!item.Arguments.IsEmpty)
            {
                var rules = writer.Allocate<ArgumentRule>(item.Arguments.Length);
                target->Extra = rules;
                target->Count = (nuint)item.Arguments.Length;
                foreach (var argument in item.Arguments.Span)
                    *rules++ = new ArgumentRule { Value = writer.Write(argument.Value), Pattern = argument.Pattern ? 1u : 0 };
            }
            target++;
        }
    }

    internal static bool HasFeature(string name)
    {
        byte* storage = stackalloc byte[StackLimit];
        var buffer = new Buffer(storage, StackLimit);
        try { return HasFeatureNative(buffer.Write(name)) != 0; }
        finally { buffer.Dispose(); }
    }

    [LibraryImport(Library, EntryPoint = "skathi_has_feature")]
    private static partial int HasFeatureNative(Slice name);
}
