using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Microsoft.Extensions.Logging;
using Skathi;

if (!SkathiApplication.IsDev && args.Length == 0)
{
    Console.Error.WriteLine("Pass the path to an app.skpk followed by any application arguments.");
    return 1;
}

var builder = SkathiApplication.CreateBuilder(args);
builder.Services.AddHostedService<StartupLog>();
if (!SkathiApplication.IsDev)
    builder.Skathi.PayloadFile(args[0]).Args(args.AsMemory(1));
builder.Skathi.Setup(static ctx => StartupLog.Storage(ctx.Services.GetRequiredService<ILogger<StartupLog>>(), ctx.StorageDirectory));

var app = builder.Build();
return await app.RunAsync();

sealed partial class StartupLog(ISkathiHandle skathi, ILogger<StartupLog> logger) : BackgroundService
{
    [LoggerMessage(1, LogLevel.Information, "Storage directory is {Directory}")]
    internal static partial void Storage(ILogger logger, string? directory);

    [LoggerMessage(2, LogLevel.Information, "Skathi is ready")]
    private static partial void Ready(ILogger logger);

    protected override async Task ExecuteAsync(CancellationToken stoppingToken)
    {
        if (await skathi.Ready.WaitAsync(stoppingToken))
            Ready(logger);
    }
}
