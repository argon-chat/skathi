using System;
using System.IO;
using System.Runtime.CompilerServices;

namespace Skathi;

internal static class HostQueries
{
    [ModuleInitializer]
    internal static void Answer()
    {
        var args = Environment.CommandLine.Contains("--sk-host-", StringComparison.Ordinal)
            ? Environment.GetCommandLineArgs() : null;
        if (args is not { Length: 2 } || args[1] is not ("--sk-host-info" or "--sk-host-types"))
        {
            SkathiApplication.RunIsolateHelperIfRequested();
            return;
        }
        try
        {
            if (args[1] == "--sk-host-info")
                Console.WriteLine(SkathiApplication.HostInfo());
            else
            {
                string name = Path.GetFileName(args[0]);
                if (OperatingSystem.IsWindows() || name.EndsWith(".dll", StringComparison.OrdinalIgnoreCase))
                    name = Path.GetFileNameWithoutExtension(name);
                string path = Path.Combine(AppContext.BaseDirectory, name + ".skathi.d.ts");
                using var input = File.OpenRead(path);
                input.CopyTo(Console.OpenStandardOutput());
            }
            Environment.Exit(0);
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"Cannot answer {args[1]}. Rebuild the host with the matching Skathi engine. {error.GetBaseException().Message}");
            Environment.Exit(1);
        }
    }
}
