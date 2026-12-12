using System;
using System.IO;
using System.Runtime.CompilerServices;

namespace Skathi;

internal static class HostQueries
{
    [ModuleInitializer]
    internal static void Answer()
    {
        if (!Environment.CommandLine.Contains("--sk-host-", StringComparison.Ordinal)) return;
        var args = Environment.GetCommandLineArgs();
        if (args.Length != 2 || args[1] is not ("--sk-host-info" or "--sk-host-types")) return;
        try
        {
            if (args[1] == "--sk-host-info")
                Console.WriteLine(SkathiApplication.HostInfo());
            else
            {
                string name = Path.GetFileNameWithoutExtension(args[0]);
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
