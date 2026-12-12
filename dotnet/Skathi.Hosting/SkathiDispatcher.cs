namespace Skathi;

/// <summary>Posts work to the VM thread from hosted services and background tasks.</summary>
public interface ISkathiDispatcher
{
    /// <summary>Queues a synchronous callback for the current page. Cancellation can skip work before it starts.</summary>
    /// <exception cref="ArgumentNullException">The callback is null.</exception>
    /// <exception cref="InvalidOperationException">The engine is not active.</exception>
    /// <exception cref="OperationCanceledException">The work was canceled, discarded on reload or stopped at shutdown.</exception>
    /// <exception cref="SkathiException">The queue is full or the engine rejected the work.</exception>
    /// <exception cref="Exception">The callback failed. The returned task carries the original exception.</exception>
    Task InvokeAsync(Action<SkathiHostContext> action, CancellationToken cancellationToken = default);
}

internal sealed class SkathiDispatcher : ISkathiDispatcher
{
    internal volatile Engine? Active;

    /// <inheritdoc/>
    public Task InvokeAsync(Action<SkathiHostContext> action, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(action);
        if (cancellationToken.IsCancellationRequested)
            return Task.FromCanceled(cancellationToken);
        var engine = Active ?? throw new InvalidOperationException("Await Skathi readiness before dispatching work.");
        return engine.Post(action, cancellationToken);
    }
}
