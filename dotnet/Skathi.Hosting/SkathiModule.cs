namespace Skathi;

/// <summary>Generates a native module from a partial class and its annotated methods.</summary>
[AttributeUsage(AttributeTargets.Class, Inherited = false)]
public sealed class SkathiModuleAttribute(string name) : Attribute
{
    /// <summary>The module name without the native: prefix.</summary>
    public string Name { get; } = name;
}

/// <summary>Exports a synchronous method under the given name or its camel-case name.</summary>
[AttributeUsage(AttributeTargets.Method, Inherited = false)]
public sealed class SkathiFunctionAttribute(string? name = null) : Attribute
{
    /// <summary>The explicit JavaScript name, if supplied.</summary>
    public string? Name { get; } = name;
}

/// <summary>Exports a Task or ValueTask as a JavaScript promise.</summary>
[AttributeUsage(AttributeTargets.Method, Inherited = false)]
public sealed class SkathiTaskAttribute(string? name = null) : Attribute
{
    /// <summary>The explicit JavaScript name, if supplied.</summary>
    public string? Name { get; } = name;
}

/// <summary>Declares a typed event on a native module.</summary>
[AttributeUsage(AttributeTargets.Class, AllowMultiple = true, Inherited = false)]
public sealed class SkathiEventAttribute<T>(string name) : Attribute
{
    /// <summary>The event name passed to on, off and EmitTo.</summary>
    public string Name { get; } = name;
}

/// <summary>Overrides the camel-case JavaScript name of a record property.</summary>
[AttributeUsage(AttributeTargets.Property)]
public sealed class SkathiNameAttribute(string name) : Attribute
{
    /// <summary>The JavaScript property name.</summary>
    public string Name { get; } = name;
}

/// <summary>Implemented by the source generator for a class annotated with SkathiModule.</summary>
public interface ISkathiModule<T> where T : class, ISkathiModule<T>
{
    /// <summary>The name used by native: imports.</summary>
    static abstract string ModuleName { get; }

    /// <summary>Constructs the instance from the host's root provider.</summary>
    /// <exception cref="InvalidOperationException">A constructor dependency was not registered.</exception>
    /// <exception cref="Exception">The constructor or one of its dependency factories failed.</exception>
    static abstract T Create(IServiceProvider services);

    /// <summary>Registers the generated mappings, handlers and events.</summary>
    /// <exception cref="ArgumentException">A declaration is invalid or duplicated.</exception>
    /// <exception cref="InvalidOperationException">Module configuration has finished.</exception>
    /// <exception cref="NotSupportedException">A required value mapping is missing.</exception>
    void Configure(SkathiModuleBuilder module);
}
