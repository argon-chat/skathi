using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Skathi.Generators;

var platform = (string)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES")!;
var references = platform.Split(Path.PathSeparator).Select(path => MetadataReference.CreateFromFile(path));
var baseline = CSharpCompilation.Create("Modules", references: references,
    options: new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary, nullableContextOptions: NullableContextOptions.Enable));

const string actions = """
    using Skathi;
    using System.Threading;
    using System.Threading.Tasks;
    namespace Sample;
    [SkathiModule("users")]
    [SkathiEvent<User>("changed")]
    public sealed partial class UsersModule(IUsers users)
    {
        [SkathiTask("find")]
        public Task<User?> Get(int id, CancellationToken token) => users.Get(id, token);
        [SkathiFunction]
        public User?[] Echo(User?[] values) => values;
    }
    public interface IUsers { Task<User?> Get(int id, CancellationToken token); }
    """;
const string records = """
    namespace Sample;
    public sealed record User(int Id, string? DisplayName);
    """;
const string extra = """
    using Skathi;
    namespace Sample;
    [SkathiModule("other")]
    public sealed partial class Other
    {
        [SkathiFunction]
        public static string Read() => "item";
    }
    public static class Setup
    {
        public static void Register(SkathiBuilder builder) => builder.Module<UsersModule>().Module<Other>();
    }
    """;

var dto = Parse(records, "User.cs");
var methods = Parse(actions, "UsersModule.cs");
var registration = Parse(extra, "Extra.cs");
var input = baseline.AddSyntaxTrees(dto, methods, registration);
GeneratorDriver driver = CSharpGeneratorDriver.Create([new ModuleGenerator().AsSourceGenerator()],
    driverOptions: new GeneratorDriverOptions(IncrementalGeneratorOutputKind.None, trackIncrementalGeneratorSteps: true));
var initial = Compile(input);
Check(initial.Contains("export function find(id: number): Promise<User | null>;"), "task signature");
Check(initial.Contains("export function echo(values: (User | null)[]): (User | null)[];"), "nullable elements");
Check(initial.Contains("displayName: string | null;") && initial.Contains("on(event: \\\"changed\\\""), "typed event");
Check(initial.Contains("global::Sample.UsersModule.SkathiTypeScript)]")
    && initial.Contains("global::Sample.Other.SkathiTypeScript)]"), "chained registrations");

var renamed = Parse(records.Replace("DisplayName", "Label"), "User.cs");
var updated = input.ReplaceSyntaxTree(dto, renamed);
var edited = Compile(updated);
Check(edited.Contains("label: string | null;") && !edited.Contains("displayName"), "DTO edit");
CheckEdits(1);
var again = Compile(updated.AddSyntaxTrees(Parse("internal class Unrelated { }", "Other.cs")));
Check(again == edited, "unrelated edit changed generated output");
CheckEdits(0);
var changed = Compile(updated.ReplaceSyntaxTree(methods, Parse(actions.Replace("find", "load"), "UsersModule.cs")));
Check(changed.Contains("export function load(") && !changed.Contains("export function find("), "changed JS name");
CheckEdits(1);
var removed = Compile(updated.ReplaceSyntaxTree(registration, Parse(extra.Replace(".Module<Other>()", ""), "Extra.cs")));
Check(!removed.Contains("global::Sample.Other.SkathiTypeScript)]")
    && removed.Contains("global::Sample.UsersModule.SkathiTypeScript)]"), "removed registration");
var empty = Compile(input.RemoveSyntaxTrees(registration));
Check(!empty.Contains("Skathi.NativeTypes"), "stale declarations after removing the last registration");

var overloaded = Compile(baseline.AddSyntaxTrees(Parse("""
    using Skathi;
    [SkathiModule("catalog")]
    partial class Catalog
    {
        [SkathiFunction("byId")] Item Load(int id) => new() { Id = id };
        [SkathiFunction("byName")] Item Load(string name) => new() { Id = name.Length };
        [SkathiFunction] Item Echo(Item item) => item;
    }
    sealed record Item { public required int Id { get; init; } }
    """, "Catalog.cs")));
Check(overloaded.Contains("byId(id: number): Item;") && overloaded.Contains("byName(name: string): Item;"), "overload names");

Reject("SKA001", """[SkathiModule("sample")] class Bad { }""", "Bad");
Reject("SKA002", Module("""[SkathiFunction("then")] int Read() => 0;"""), "SkathiFunction");
Reject("SKA002", Module("""[SkathiFunction("bad-name")] int Read() => 0;"""), "bad-name");
Reject("SKA002", Module("""[SkathiFunction] int On() => 0;"""), "SkathiFunction");
Reject("SKA003", Module("""[SkathiFunction] int Run() => 1; [SkathiTask("run")] Task<int> Other() => Task.FromResult(1);"""), "run");
Reject("SKA004", Module("[SkathiFunction] int Run() => 1; [SkathiFunction] int Run(int i) => i;"), "SkathiFunction");
Reject("SKA005", Module("[SkathiTask] int Read() => 1;"), "Read");
Reject("SKA005", Module("[SkathiFunction] int Read(CancellationToken token) => 1;"), "token");
Reject("SKA006", Module("[SkathiFunction] int Read(System.DateTime time) => 1;"), "time");
Reject("SKA006", Module("[SkathiFunction] object Read() => new();"), "Read");
Reject("SKA006", Module("[SkathiFunction] HostFile Read(HostFile input) => input;"), "Read");
Reject("SKA006", Module("[SkathiFunction] Item Read(Item input) => input;")
    + "record Item(HostFile?[] Files);", "Read");
Reject("SKA006", """
    [SkathiModule("test"), SkathiEvent<HostFile>("changed")]
    partial class Bad { }
    """, "SkathiEvent");
Reject("SKA006", Module("[SkathiFunction] int[,] Read() => new int[1, 1];"), "Read");
Reject("SKA003", Module("[SkathiFunction] int Read(Item item) => 1;")
    + """record Item(int Id, [property: SkathiName("id")] string Key);""", "SkathiName");
Reject("SKA007", Module("[SkathiFunction] int Read(Node node) => 1;") + "record Node(Node? Next, int Id);", "Next");
Reject("SKA003", """
    [SkathiModule("test"), SkathiEvent<int>("same"), SkathiEvent<string>("same")]
    partial class Bad { }
    """, "same");
Reject("SKA003", """
    [SkathiModule("test")] partial class First { }
    [SkathiModule("test")] partial class Second { }
    static class Setup { public static void Use(SkathiBuilder builder) => builder.Module<First>().Module<Second>(); }
    """, "SkathiModule");

Console.WriteLine("Generator contracts passed");

static string Module(string members) => "[SkathiModule(\"test\")] partial class Bad { " + members + " }";

static SyntaxTree Parse(string code, string path) => CSharpSyntaxTree.ParseText(code, path: path);

string Compile(CSharpCompilation compilation)
{
    driver = driver.RunGeneratorsAndUpdateCompilation(compilation, out var output, out var diagnostics);
    var errors = diagnostics.Concat(output.GetDiagnostics()).Where(d => d.Severity >= DiagnosticSeverity.Warning);
    Check(!errors.Any(), string.Join(Environment.NewLine, errors));
    return string.Join("\n", driver.GetRunResult().GeneratedTrees.Select(t => t.ToString()));
}

void CheckEdits(int expected)
{
    var steps = driver.GetRunResult().Results.Single().TrackedSteps["SkathiBindings"];
    var reasons = steps.SelectMany(step => step.Outputs).Select(output => output.Reason).ToList();
    Check(reasons.Count == 2 && reasons.Count(reason => reason == IncrementalStepRunReason.Modified) == expected
        && reasons.All(reason => reason is IncrementalStepRunReason.Modified or IncrementalStepRunReason.Unchanged
            or IncrementalStepRunReason.Cached), "unexpected invalidation: " + string.Join(", ", reasons));
}

void Reject(string id, string declaration, string expected)
{
    const string imports = "using Skathi; using System.Threading; using System.Threading.Tasks;\n";
    var source = Parse(imports + declaration, "Invalid.cs");
    var result = driver.RunGenerators(baseline.AddSyntaxTrees(source)).GetRunResult();
    Check(result.Diagnostics.Length == 1, $"{id}: {string.Join(", ", result.Diagnostics)}");
    var error = result.Diagnostics[0];
    Check(error.Id == id && error.Severity == DiagnosticSeverity.Error && error.Location.SourceTree == source
        && source.GetText().ToString(error.Location.SourceSpan).Contains(expected), error.ToString());
}

static void Check(bool success, string message)
{
    if (!success) throw new InvalidOperationException(message);
}
