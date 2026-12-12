using Skathi;

Console.WriteLine("Starting user code");
var builder = SkathiApplication.CreateBuilder(args);
builder.Skathi.Module<Live>()
    .Visible(Environment.GetEnvironmentVariable("SK_TEST_HIDDEN") != "1")
    .Activate(false)
    .PayloadFile("unused.skpk");
return await builder.Build().RunAsync();

[SkathiModule("live")]
internal sealed partial class Live
{
    [SkathiFunction]
    public static string Render(string label, string instance)
    {
        Console.WriteLine($"render {Environment.ProcessId} {instance} {label} first");
        return label;
    }

    [SkathiFunction]
    public static int First() => 1;
}
