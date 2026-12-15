# Skathi for .NET

[Skathi](https://skathi.land) renders Vue and Svelte apps natively, without a webview. These packages run it
inside a .NET program, in the same process as your services.

- `Skathi.Hosting`: the Generic Host integration, the native module generator and the build targets.
- `Skathi.Runtime.<rid>`: the prebuilt engine for one platform (`win-x64`, `linux-x64`, `linux-arm64`,
  `osx-arm64`), with a production and a development build.

Reference both at the same version:

```sh
dotnet add package Skathi.Hosting
dotnet add package Skathi.Runtime.win-x64
```

```csharp
using Skathi;

var builder = SkathiApplication.CreateBuilder(args);
builder.Skathi.Module<Counter>()
    .PayloadFile(Path.Combine(AppContext.BaseDirectory, "app.skpk"));
return await builder.Build().RunAsync();

[SkathiModule("counter")]
sealed partial class Counter
{
    [SkathiFunction]
    public static int Twice(int value) => checked(value * 2);
}
```

The [.NET host guide](https://skathi.land/embedding/dotnet/) starts from a counter sample and covers `sk dev`,
typed modules and publishing with NativeAOT.
