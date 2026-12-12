using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Skathi;

namespace Generated;

internal static class GeneratedModules
{
    internal static async Task RunAsync(string payload)
    {
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(25));
        var builder = SkathiApplication.CreateBuilder();
        builder.Services.AddSingleton<IUserService, Users>();
        builder.Services.AddScoped<Request>();
        builder.Skathi.Visible(false).Activate(false).PayloadFile(payload)
            .Module<UsersModule>()
            .Module("identity", static module => module.Function("id", static (int id) => id));

        await using var app = builder.Build();
        var host = app.Skathi;
        await app.StartAsync(deadline.Token);
        await app.WaitForShutdownAsync(deadline.Token);
        var exit = await host.Completion;
        if (exit is not { Clean: true, ExitCode: 42 })
            throw new InvalidOperationException($"Generated bindings failed ({exit.ExitCode}). {exit.Summary}");
    }
}

internal sealed record User(int Id, [property: SkathiName("display-name")] string Name, Profile? Profile, byte[] Bytes);
internal sealed record Profile(string?[] Tags, Scores? Scores);
internal readonly record struct Scores(int[] Points, int? Rank);
internal sealed class Request
{
    internal string Id { get; } = Guid.NewGuid().ToString();
}

internal interface IUserService
{
    int Count { get; }
    Task<User?> GetAsync(int id, CancellationToken token);
}

internal sealed class Users : IUserService
{
    public int Count => 3;

    public async Task<User?> GetAsync(int id, CancellationToken token)
    {
        if (!token.CanBeCanceled) throw new InvalidOperationException("Missing task cancellation.");
        await Task.Yield();
        return id == 0 ? null : new User(id, "Анна", new Profile(["a", null], new Scores([3, 5], null)), [7, 9]);
    }
}

[SkathiModule("users")]
[SkathiEvent<User>("changed")]
internal sealed partial class UsersModule(IUserService users, ISkathiHandle host)
{
    [SkathiFunction]
    public int Count() => users.Count;

    [SkathiTask]
    public Task<User?> Get(int id, CancellationToken token) => users.GetAsync(id, token);

    [SkathiTask("save")]
    public ValueTask<User?[]> SaveAsync(User?[] values, SkathiCaller caller, IServiceProvider services, CancellationToken token)
    {
        if (!caller.IsApp || !token.CanBeCanceled || services.GetRequiredService<Request>().Id.Length == 0)
            throw new InvalidOperationException("Missing handler context.");
        return ValueTask.FromResult(values);
    }

    [SkathiFunction("signal")]
    public void Notify(User user)
    {
        if (!host.EmitTo("users", "changed", user)) throw new InvalidOperationException("Event rejected.");
    }

    [SkathiTask]
    public static async Task Flush() => await Task.Yield();

    [SkathiFunction]
    public static ReadOnlyMemory<byte> Binary(ReadOnlyMemory<byte> data) => data;

    [SkathiFunction]
    public static string?[][] Matrix(string?[][] values) => values;

    [SkathiFunction]
    public static string First(string[] labels) => labels[0];

    [SkathiFunction]
    public static int? Add(int a, int b, int c, int d, int? e) => a + b + c + d + e;
}

[SkathiModule("unregistered")]
internal sealed partial class UnregisteredModule
{
    [SkathiFunction]
    public int Count() => 0;
}
