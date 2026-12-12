using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Skathi;

/// <summary>A synchronous JavaScript entry point. Its arguments and result belong to the same callback.</summary>
public delegate JsValue JsCallback(JsCall call);

/// <summary>Local arguments and receiver of one invocation, including reentrant calls.</summary>
public readonly ref struct JsCall
{
    internal JsCall(JsContext context, JsValue receiver, ReadOnlySpan<JsValue> arguments)
    {
        Js = context;
        This = receiver;
        Arguments = arguments;
    }

    /// <summary>The context for this call.</summary>
    public JsContext Js { get; }

    /// <summary>The receiver or new.target for a constructor.</summary>
    public JsValue This { get; }

    /// <summary>The arguments supplied by the page.</summary>
    public ReadOnlySpan<JsValue> Arguments { get; }

    /// <summary>Reads an argument without JavaScript coercion.</summary>
    /// <exception cref="IndexOutOfRangeException">The argument is missing.</exception>
    /// <exception cref="ArgumentException">A fractional number was supplied for an integer.</exception>
    /// <exception cref="InvalidOperationException">The type or context is invalid.</exception>
    /// <exception cref="NotSupportedException">The target type requires a custom conversion.</exception>
    /// <exception cref="OverflowException">The argument is outside the target type's range.</exception>
    public T Argument<T>(int index) => Js.Read<T>(Arguments[index]);

    /// <summary>Requires an exact argument count.</summary>
    /// <exception cref="ArgumentException">The count differs from the declared arity.</exception>
    public void Require(int count)
    {
        if (Arguments.Length != count)
            throw new ArgumentException($"Expected {count} arguments, received {Arguments.Length}.");
    }
}

internal sealed unsafe class JsRegistration(JsCallback? callback, object? instance = null, ulong brand = 0)
{
    private readonly JsCallback? handler = callback;
    private readonly object? target = instance;

    internal JsBinding Allocate() => new()
    {
        User = GCHandle<JsRegistration>.ToIntPtr(new GCHandle<JsRegistration>(this)),
        Invoke = handler is null ? null : &Invoke,
        Release = &Release,
        Brand = brand
    };

    internal static T Get<T>(nint address) where T : class =>
        GCHandle<JsRegistration>.FromIntPtr(address).Target!.target as T
        ?? throw new InvalidOperationException("The receiver belongs to a different managed class.");

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Release(nint user)
    {
        try
        {
            using var registration = GCHandle<JsRegistration>.FromIntPtr(user);
            if (registration.Target!.target is IDisposable resource) resource.Dispose();
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"Unable to dispose a managed JavaScript instance. {error.Message}");
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int Invoke(nint user, ulong scope, JsValue receiver, JsValue* args, nuint count, JsValue* result)
    {
        try
        {
            var js = new JsContext(JsPage.Current, scope);
            var call = new JsCall(js, receiver, new ReadOnlySpan<JsValue>(args, checked((int)count)));
            var registration = GCHandle<JsRegistration>.FromIntPtr(user).Target!;
            *result = registration.handler!(call);
            return 0;
        }
        catch (Exception error)
        {
            try
            {
                *result = new JsContext(JsPage.Current, scope).Error(error.Message,
                    error is ArgumentException or InvalidOperationException or OverflowException or IndexOutOfRangeException);
            }
            catch { *result = default; }
            return 1;
        }
    }
}

public readonly ref partial struct JsContext
{
    internal JsValue Error(string message, bool type = false) =>
        Apply(new(JsOperation.Error) { Kind = type ? 1u : 0u }, message);

    internal JsValue Register(string name, JsRequest request, JsRegistration registration)
    {
        Validate(request.X);
        ArgumentNullException.ThrowIfNull(name);
        JsNative.Execute(token, ref request, name, registration: registration);
        return request.X;
    }

    /// <summary>Creates a native function. Check variadic calls in the handler with JsCall.Require.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentOutOfRangeException">The arity is negative.</exception>
    /// <exception cref="InvalidOperationException">The name or context is invalid.</exception>
    public JsValue CreateFunction(string name, int arity, JsCallback handler)
    {
        ArgumentNullException.ThrowIfNull(handler);
        ArgumentOutOfRangeException.ThrowIfNegative(arity);
        return Register(name, new JsRequest { Kind = (uint)arity }, new JsRegistration(handler));
    }

    /// <summary>Installs a function with direct access to the caller, receiver and arguments.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="ArgumentOutOfRangeException">The arity is negative.</exception>
    /// <exception cref="InvalidOperationException">The target or context is invalid.</exception>
    /// <exception cref="JsException">The property write threw.</exception>
    public void SetFunction(JsValue target, string name, int arity, JsCallback handler) =>
        Set(target, name, CreateFunction(name, arity, handler));

    /// <summary>Installs a typed zero-argument function.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="InvalidOperationException">The target or context is invalid.</exception>
    /// <exception cref="JsException">The property write threw.</exception>
    public void SetFunction<TResult>(JsValue target, string name, Func<TResult> handler)
    {
        ArgumentNullException.ThrowIfNull(handler);
        SetFunction(target, name, 0, call =>
        {
            call.Require(0);
            return call.Js.Write(handler());
        });
    }

    /// <summary>Installs a typed one-argument function.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="InvalidOperationException">The target or context is invalid.</exception>
    /// <exception cref="JsException">The property write threw.</exception>
    public void SetFunction<T, TResult>(JsValue target, string name, Func<T, TResult> handler)
    {
        ArgumentNullException.ThrowIfNull(handler);
        SetFunction(target, name, 1, call =>
        {
            call.Require(1);
            return call.Js.Write(handler(call.Argument<T>(0)));
        });
    }

    /// <summary>Installs a typed two-argument function.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="InvalidOperationException">The target or context is invalid.</exception>
    /// <exception cref="JsException">The property write threw.</exception>
    public void SetFunction<T1, T2, TResult>(JsValue target, string name, Func<T1, T2, TResult> handler)
    {
        ArgumentNullException.ThrowIfNull(handler);
        SetFunction(target, name, 2, call =>
        {
            call.Require(2);
            return call.Js.Write(handler(call.Argument<T1>(0), call.Argument<T2>(1)));
        });
    }

    internal T Read<T>(JsValue value)
    {
        if (typeof(T) == typeof(JsValue)) return Unsafe.As<JsValue, T>(ref value);
        if (typeof(T) == typeof(bool))
        {
            bool result = GetBoolean(value);
            return Unsafe.As<bool, T>(ref result);
        }
        if (typeof(T) == typeof(string))
        {
            string result = GetString(value);
            return Unsafe.As<string, T>(ref result);
        }
        if (typeof(T) == typeof(double))
        {
            double result = GetNumber(value);
            return Unsafe.As<double, T>(ref result);
        }
        if (typeof(T) == typeof(int))
        {
            double number = GetNumber(value);
            int result = checked((int)number);
            if (result != number) throw new ArgumentException("Expected a whole number.");
            return Unsafe.As<int, T>(ref result);
        }
        throw new NotSupportedException("Use JsCall.Arguments and the JavaScript context for this conversion.");
    }

    internal JsValue Write<T>(T value)
    {
        if (typeof(T) == typeof(JsValue)) return Unsafe.As<T, JsValue>(ref value);
        if (typeof(T) == typeof(bool)) return Boolean(Unsafe.As<T, bool>(ref value));
        if (typeof(T) == typeof(string)) return String(Unsafe.As<T, string?>(ref value));
        if (typeof(T) == typeof(double)) return Number(Unsafe.As<T, double>(ref value));
        if (typeof(T) == typeof(int)) return Number(Unsafe.As<T, int>(ref value));
        throw new NotSupportedException("Use a JsCallback and return a local value for this conversion.");
    }
}
