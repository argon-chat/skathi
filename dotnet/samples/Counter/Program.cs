using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Skathi;

var builder = SkathiApplication.CreateBuilder(args);
builder.Services.AddSingleton(new Session(args is ["--verify"]));
builder.Services.AddHostedService<Clock>();
builder.Skathi.Module<Counter>();
if (!SkathiApplication.IsDev)
    builder.Skathi.PayloadFile(Path.Combine(AppContext.BaseDirectory, "app.skpk"));
return await builder.Build().RunAsync();

sealed class Session(bool verify)
{
    public bool Verify { get; } = verify;
    public TaskCompletionSource Started { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
}

sealed class Clock(ISkathiHandle host, Session session) : BackgroundService
{
    /// <exception cref="OperationCanceledException">The host is shutting down.</exception>
    /// <exception cref="SkathiException">The engine failed to start or rejected the clock event.</exception>
    protected override async Task ExecuteAsync(CancellationToken stoppingToken)
    {
        if (!await host.Ready.WaitAsync(stoppingToken)) return;
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1));
        session.Started.SetResult();
        try
        {
            while (await timer.WaitForNextTickAsync(stoppingToken))
                host.EmitTo("counter", "time", DateTime.Now.ToString("HH:mm:ss"));
        }
        finally
        {
            Console.WriteLine("Counter service stopped");
        }
    }
}

[SkathiModule("counter")]
[SkathiEvent<string>("time")]
[SkathiEvent<int>("changed")]
sealed partial class Counter(ISkathiHandle host, Session session)
{
    private int count;

    [SkathiFunction]
    public bool Verify() => session.Verify;

    [SkathiFunction]
    public int Read() => Volatile.Read(ref count);

    /// <exception cref="ArgumentOutOfRangeException">The increment must be positive.</exception>
    /// <exception cref="OperationCanceledException">The page closed before the service was ready.</exception>
    /// <exception cref="SkathiException">The native event could not be delivered.</exception>
    [SkathiTask]
    public async Task<int> Add(int amount, CancellationToken token)
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(amount);
        await session.Started.Task.WaitAsync(token);
        int value = Interlocked.Add(ref count, amount);
        host.EmitTo("counter", "changed", value);
        return value;
    }
}
