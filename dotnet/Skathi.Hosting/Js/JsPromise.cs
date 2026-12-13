namespace Skathi;

public readonly ref partial struct JsContext
{
    /// <summary>Converts a managed task into a JavaScript Promise. Only owned results may cross the asynchronous boundary.</summary>
    /// <exception cref="ArgumentNullException">The task is null.</exception>
    /// <exception cref="InvalidOperationException">The callback expired or the result type is a borrowed value.</exception>
    /// <exception cref="JsException">The engine could not create the Promise.</exception>
    public JsValue Promise<T>(Task<T> task)
    {
        ArgumentNullException.ThrowIfNull(task);
        return Promise(new ValueTask<T>(task));
    }

    /// <summary>Delivers a value task's result on the VM thread, canceling pending delivery on reload.</summary>
    /// <exception cref="InvalidOperationException">The callback expired or the result type is a borrowed value.</exception>
    /// <exception cref="JsException">The engine could not create the Promise.</exception>
    public JsValue Promise<T>(ValueTask<T> task)
    {
        if (typeof(T) == typeof(JsValue))
            throw new InvalidOperationException("Return owned data from an asynchronous function.");
        var request = new JsRequest(JsOperation.Promise);
        Execute(ref request);
        if (task.IsCompleted)
        {
            try { Call(request.Y, Undefined, Write(task.GetAwaiter().GetResult())); }
            catch (Exception error) { Call(request.Z, Undefined, Error(error.Message)); }
        }
        else
        {
            DeliverAsync(page, task, Retain(request.Y), Retain(request.Z));
        }
        return request.X;
    }

    private static async void DeliverAsync<T>(JsPage owner, ValueTask<T> task, JsReference resolve, JsReference reject)
    {
        try
        {
            T result = default!;
            string? fault = null;
            try { result = await task.AsTask().WaitAsync(owner.Closed).ConfigureAwait(false); }
            catch (OperationCanceledException) when (owner.Closed.IsCancellationRequested) { return; }
            catch (Exception error) { fault = error.Message; }

            await owner.PostAsync(js =>
            {
                try
                {
                    if (fault is null)
                    {
                        js.Call(js.Restore(resolve), js.Undefined, js.Write(result));
                        return;
                    }
                }
                catch (Exception error) { fault = error.Message; }
                js.Call(js.Restore(reject), js.Undefined, js.Error(fault));
            }).ConfigureAwait(false);
        }
        catch (OperationCanceledException) { }
        catch (Exception error) { Console.Error.WriteLine($"Unable to settle the JavaScript Promise. {error.Message}"); }
        finally
        {
            resolve.Dispose();
            reject.Dispose();
        }
    }

    /// <summary>Installs a Task-returning handler over owned data with a page lifetime token.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="InvalidOperationException">The target, context or argument type is invalid.</exception>
    /// <exception cref="JsException">The property write threw.</exception>
    public void SetAsyncFunction<T, TResult>(JsValue target, string name, Func<T, CancellationToken, Task<TResult>> handler)
    {
        ArgumentNullException.ThrowIfNull(handler);
        SetValueTaskFunction<T, TResult>(target, name, (value, token) => new ValueTask<TResult>(handler(value, token)));
    }

    /// <summary>Installs a ValueTask-returning handler over owned data with a page lifetime token.</summary>
    /// <exception cref="ArgumentNullException">The name or handler is null.</exception>
    /// <exception cref="InvalidOperationException">The target, context or argument type is invalid.</exception>
    /// <exception cref="JsException">The property write threw.</exception>
    public void SetValueTaskFunction<T, TResult>(JsValue target, string name, Func<T, CancellationToken, ValueTask<TResult>> handler)
    {
        ArgumentNullException.ThrowIfNull(handler);
        if (typeof(T) == typeof(JsValue) || typeof(TResult) == typeof(JsValue))
            throw new InvalidOperationException("Use owned data for async arguments and results.");
        SetFunction(target, name, 1, call =>
        {
            call.Require(1);
            T input = call.Argument<T>(0);
            ValueTask<TResult> pending;
            try { pending = handler(input, call.Js.Lifetime); }
            catch (Exception error) { pending = ValueTask.FromException<TResult>(error); }
            return call.Js.Promise(pending);
        });
    }

    /// <summary>Awaits a JS Promise and copies a primitive result into managed storage.</summary>
    /// <exception cref="InvalidOperationException">The callback, Promise or result type is invalid.</exception>
    /// <exception cref="JsException">The Promise rejected or the handler registration threw.</exception>
    /// <exception cref="OperationCanceledException">The request was canceled or its page closed.</exception>
    /// <exception cref="NotSupportedException">The target type requires a custom conversion.</exception>
    /// <exception cref="ArgumentException">The Promise returned a fractional number for an integer.</exception>
    /// <exception cref="OverflowException">The value exceeds the target type's range.</exception>
    public Task<T> AwaitAsync<T>(JsValue promise, CancellationToken cancellationToken = default) =>
        AwaitAsync<T>(promise, static (js, value) => js.Read<T>(value), cancellationToken);

    /// <summary>Decodes an owned result on the VM thread. Cancellation disposes an undelivered <see cref="IDisposable"/> result.</summary>
    /// <exception cref="ArgumentNullException">The decoder is null.</exception>
    /// <exception cref="InvalidOperationException">The callback, Promise or result type is invalid.</exception>
    /// <exception cref="JsException">The Promise rejected or handler registration threw.</exception>
    /// <exception cref="OperationCanceledException">The request was canceled or its page closed.</exception>
    /// <exception cref="Exception">The supplied decoder failed.</exception>
    public Task<T> AwaitAsync<T>(JsValue promise, Func<JsContext, JsValue, T> decode,
        CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(decode);
        if (typeof(T) == typeof(JsValue)) throw new InvalidOperationException("Decode to owned data or a JsReference.");
        if (Kind(promise) != JsKind.Promise) throw new InvalidOperationException("Expected a JavaScript Promise.");
        if (cancellationToken.IsCancellationRequested) return Task.FromCanceled<T>(cancellationToken);
        var completion = new TaskCompletionSource<T>(TaskCreationOptions.RunContinuationsAsynchronously);
        var fulfilled = CreateFunction("fulfilled", 1, call =>
        {
            if (!completion.Task.IsCompleted)
            {
                try
                {
                    var result = decode(call.Js, call.Arguments[0]);
                    if (!completion.TrySetResult(result) && result is IDisposable owned) owned.Dispose();
                }
                catch (Exception error) { completion.TrySetException(error); }
            }
            return call.Js.Undefined;
        });
        var rejected = CreateFunction("rejected", 1, call =>
        {
            try { call.Js.Apply(new(JsOperation.Exception, call.Arguments[0])); }
            catch (Exception error) { completion.TrySetException(error); }
            return call.Js.Undefined;
        });
        Call(Get(promise, "then"), promise, fulfilled, rejected);
        return WaitAsync(completion, Lifetime, cancellationToken);
    }

    private static async Task<T> WaitAsync<T>(TaskCompletionSource<T> completion, CancellationToken lifetime,
        CancellationToken cancellationToken)
    {
        using var closed = lifetime.UnsafeRegister(static (state, token) =>
            ((TaskCompletionSource<T>)state!).TrySetCanceled(token), completion);
        using var canceled = cancellationToken.UnsafeRegister(static (state, token) =>
            ((TaskCompletionSource<T>)state!).TrySetCanceled(token), completion);
        return await completion.Task.ConfigureAwait(false);
    }
}
