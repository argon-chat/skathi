using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

internal static unsafe class EngineProbe
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Report
    {
        internal int Status;
        internal int ExitCode;
        internal byte* Message;
        internal nuint Length;
    }

    /// <exception cref="DllNotFoundException">The selected engine or one of its dependencies is absent.</exception>
    /// <exception cref="BadImageFormatException">The engine does not match the probe architecture.</exception>
    /// <exception cref="EntryPointNotFoundException">The library does not expose host information.</exception>
    /// <exception cref="InvalidDataException">The engine failed the version or mode check.</exception>
    /// <exception cref="JsonException">The engine returned an invalid host information document.</exception>
    /// <exception cref="OverflowException">The result exceeds the maximum text length.</exception>
    internal static void Check(string path, string version, string mode)
    {
        var engine = NativeLibrary.Load(path);
        var info = (delegate* unmanaged[Cdecl]<Report>)NativeLibrary.GetExport(engine, "skathi_host_info");
        var free = (delegate* unmanaged[Cdecl]<Report, void>)NativeLibrary.GetExport(engine, "skathi_result_free");
        var report = info();
        try
        {
            string text = Encoding.UTF8.GetString(report.Message, checked((int)report.Length));
            if (report.Status != 0) throw new InvalidDataException(text);
            using var json = JsonDocument.Parse(text);
            string? actual = json.RootElement.GetProperty("skathi").GetString();
            string? kind = json.RootElement.GetProperty("mode").GetString();
            if (actual != version || kind != mode)
                throw new InvalidDataException($"Expected Skathi {version} {mode}, found {actual} {kind}. Use a matching engine kit.");
            Console.WriteLine($"Loaded Skathi {actual} {kind} for {RuntimeInformation.RuntimeIdentifier}");
        }
        finally
        {
            free(report);
        }
    }
}
