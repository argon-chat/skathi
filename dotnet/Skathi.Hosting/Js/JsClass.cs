namespace Skathi;

public readonly ref partial struct JsContext
{
    private static ulong nextBrand;

    /// <summary>Creates a constructor with a private receiver brand and a shared prototype.</summary>
    /// <exception cref="ArgumentNullException">The name or constructor is null.</exception>
    /// <exception cref="ArgumentOutOfRangeException">The arity is negative.</exception>
    /// <exception cref="InvalidOperationException">The name or context is invalid.</exception>
    /// <exception cref="JsException">The JavaScript prototype lookup failed.</exception>
    public JsClass<T> CreateClass<T>(string name, int arity, Func<JsCall, T> constructor) where T : class
    {
        ArgumentNullException.ThrowIfNull(constructor);
        ArgumentOutOfRangeException.ThrowIfNegative(arity);
        ulong brand = Interlocked.Increment(ref nextBrand);
        var function = Register(name, new JsRequest(JsOperation.Undefined) { Kind = (uint)arity },
            new JsRegistration(call =>
            {
                call.Require(arity);
                var prototype = call.Js.Get(call.This, "prototype");
                var instance = constructor(call) ?? throw new InvalidOperationException("The constructor returned null.");
                return call.Js.Register("", new JsRequest(0, prototype), new JsRegistration(null, instance, brand));
            }));
        return new JsClass<T>(this, function, Get(function, "prototype"), brand);
    }

    internal T Instance<T>(JsValue receiver, ulong brand) where T : class
    {
        var request = new JsRequest(JsOperation.Instance, receiver) { Reference = brand };
        Execute(ref request);
        return JsRegistration.Get<T>((nint)request.Reference);
    }

    internal void CloseInstance(JsValue receiver, ulong brand) =>
        Apply(new(JsOperation.Close, receiver) { Reference = brand });

    internal void Accessor(JsValue prototype, string name, JsValue getter, JsValue setter) =>
        Apply(new(JsOperation.Accessor, prototype, getter, setter), name);
}

/// <summary>Defines members for one page-local class. The engine disposes owned instances once.</summary>
public readonly ref struct JsClass<T> where T : class
{
    private readonly JsContext js;
    private readonly JsValue prototype;
    private readonly ulong brand;

    internal JsClass(JsContext context, JsValue constructor, JsValue prototype, ulong brand)
    {
        js = context;
        Constructor = constructor;
        this.prototype = prototype;
        this.brand = brand;
    }

    /// <summary>The constructor to publish with SkathiHostContext.Expose.</summary>
    public JsValue Constructor { get; }

    /// <summary>Adds a receiver-checked method to the shared prototype.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentOutOfRangeException">The arity is negative.</exception>
    /// <exception cref="InvalidOperationException">The callback expired or registration failed.</exception>
    /// <exception cref="JsException">The property write threw.</exception>
    public void Method(string name, int arity, Func<T, JsCall, JsValue> handler)
    {
        ArgumentNullException.ThrowIfNull(handler);
        ulong identity = brand;
        js.SetFunction(prototype, name, arity, call =>
        {
            call.Require(arity);
            return handler(call.Js.Instance<T>(call.This, identity), call);
        });
    }

    /// <summary>Adds a typed getter and an optional setter to the prototype.</summary>
    /// <exception cref="ArgumentNullException">The property name or getter is null.</exception>
    /// <exception cref="InvalidOperationException">The callback expired or registration failed.</exception>
    public void Property<TValue>(string name, Func<T, TValue> get, Action<T, TValue>? set = null)
    {
        ArgumentNullException.ThrowIfNull(name);
        ArgumentNullException.ThrowIfNull(get);
        ulong identity = brand;
        var getter = js.CreateFunction("get " + name, 0,
            call => call.Js.Write(get(call.Js.Instance<T>(call.This, identity))));
        var setter = set is null ? js.Undefined : js.CreateFunction("set " + name, 1, call =>
        {
            set(call.Js.Instance<T>(call.This, identity), call.Argument<TValue>(0));
            return call.Js.Undefined;
        });
        js.Accessor(prototype, name, getter, setter);
    }

    /// <summary>Adds an explicit close method that disposes the instance and rejects later calls.</summary>
    /// <exception cref="ArgumentNullException">The method name is null.</exception>
    /// <exception cref="InvalidOperationException">The callback expired or registration failed.</exception>
    /// <exception cref="JsException">The property write threw.</exception>
    public void CloseMethod(string name = "close")
    {
        ulong identity = brand;
        js.SetFunction(prototype, name, 0, call =>
        {
            call.Require(0);
            call.Js.CloseInstance(call.This, identity);
            return call.Js.Undefined;
        });
    }
}
