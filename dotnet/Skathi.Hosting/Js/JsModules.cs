namespace Skathi;

public sealed partial class SkathiBuilder
{
    /// <summary>Enables static and dynamic imports of in-memory managed: modules in the page VM.</summary>
    /// <exception cref="InvalidOperationException">The host has already started.</exception>
    public SkathiBuilder EnableJavaScriptModules() => Set(SettingKind.ManagedModules);
}

public readonly ref partial struct JsContext
{
    /// <summary>Supplies a unique managed: module to the page's own registry for static and dynamic imports.</summary>
    /// <exception cref="ArgumentNullException">The module source is null.</exception>
    /// <exception cref="InvalidOperationException">The scope or key is invalid, or the key is already registered.</exception>
    /// <exception cref="JsException">The engine rejected the module.</exception>
    /// <exception cref="OverflowException">The encoded module exceeds the managed buffer limit.</exception>
    public void ProvideModule(string name, string source)
    {
        ArgumentNullException.ThrowIfNull(source);
        Apply(new(JsOperation.ProvideModule), name, source);
    }

    /// <summary>Starts a dynamic import, returning the page's Promise for the module namespace.</summary>
    /// <exception cref="InvalidOperationException">The context or managed module is unavailable.</exception>
    /// <exception cref="JsException">The engine could not start the import.</exception>
    public JsValue ImportModule(string name) => Apply(new(JsOperation.ImportModule), name);

    /// <summary>Starts evaluation without treating the namespace as a thenable. Returns the load Promise.</summary>
    /// <exception cref="InvalidOperationException">The context or managed module is unavailable.</exception>
    /// <exception cref="JsException">The engine could not load the module.</exception>
    public JsValue LoadModule(string name) => Apply(new(JsOperation.LoadModule), name);

    /// <summary>Gets the live namespace after module evaluation.</summary>
    /// <exception cref="InvalidOperationException">The context or evaluated module is unavailable.</exception>
    /// <exception cref="JsException">The module lookup failed.</exception>
    public JsValue ModuleNamespace(string name) => Apply(new(JsOperation.ModuleNamespace), name);

    /// <summary>Drops the registry entry. Already imported bindings keep their original identity.</summary>
    /// <exception cref="InvalidOperationException">The context or managed module is unavailable.</exception>
    public void ForgetModule(string name) => Apply(new(JsOperation.ForgetModule), name);
}
