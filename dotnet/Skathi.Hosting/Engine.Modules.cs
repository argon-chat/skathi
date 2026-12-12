using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Skathi;

internal sealed unsafe partial class Engine
{
    [StructLayout(LayoutKind.Sequential)]
    internal struct Call
    {
        internal Value* Args;
        internal nuint Count;
        internal uint Caller;
        internal ulong IsolateId;
        internal Slice IsolateName;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ModuleDescriptor
    {
        internal Slice Name;
        internal FunctionDescriptor* Functions;
        internal nuint FunctionCount;
        internal Slice* Events;
        internal nuint EventCount;
        internal TaskDescriptor* Tasks;
        internal nuint TaskCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct FunctionDescriptor
    {
        internal Slice Name;
        internal uint Arity;
        internal delegate* unmanaged[Cdecl]<nint, Call*, nint, void> Invoke;
        internal nint User;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct TaskDescriptor
    {
        internal Slice Name;
        internal uint Arity;
        internal delegate* unmanaged[Cdecl]<nint, Call*, ulong, int> Start;
        internal delegate* unmanaged[Cdecl]<nint, ulong, void> Cancel;
        internal nint User;
    }

    private static void WriteModules(ModuleSet modules, ref Options options, ref Buffer writer)
    {
        options.Modules = writer.Allocate<ModuleDescriptor>(modules.Modules.Count);
        foreach (var module in modules.Modules.Values)
        {
            var descriptor = new ModuleDescriptor
            {
                Name = writer.Write(module.Name),
                Functions = writer.Allocate<FunctionDescriptor>(module.Exports.Count - module.TaskCount),
                Events = writer.Allocate<Slice>(module.Events.Count),
                Tasks = writer.Allocate<TaskDescriptor>(module.TaskCount)
            };
            foreach (var export in module.Exports)
            {
                if (export.IsTask)
                {
                    descriptor.Tasks[descriptor.TaskCount++] = new TaskDescriptor
                    {
                        Name = writer.Write(export.Name),
                        Arity = export.Arity,
                        Start = &StartTask,
                        Cancel = &CancelTask,
                        User = export.Id
                    };
                }
                else
                {
                    descriptor.Functions[descriptor.FunctionCount++] = new FunctionDescriptor
                    {
                        Name = writer.Write(export.Name),
                        Arity = export.Arity,
                        Invoke = &Invoke,
                        User = export.Id
                    };
                }
            }
            foreach (var name in module.Events.Keys)
                descriptor.Events[descriptor.EventCount++] = writer.Write(name);
            options.Modules[options.ModuleCount++] = descriptor;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void Invoke(nint user, Call* call, nint reply)
    {
        try { ModuleSet.Find(user).Invoke(*call, reply, 0); }
        catch (Exception error) { Fail(reply, 0, error); }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int StartTask(nint user, Call* call, ulong id)
    {
        try
        {
            ModuleSet.Find(user).Invoke(*call, 0, id);
            return 0;
        }
        catch (Exception) { return 1; }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void CancelTask(nint user, ulong id)
    {
        try { ModuleSet.Find(user).Cancel(id); }
        catch (Exception) { /* Cancellation can race with host disposal. */ }
    }

    internal static void Return<T>(nint reply, SkathiCodec<T> codec, T result) => Complete(reply, 0, codec, result);

    internal static void Resolve<T>(ulong id, SkathiCodec<T> codec, T result) => Complete(0, id, codec, result);

    private static void Complete<T>(nint reply, ulong id, SkathiCodec<T> codec, T result)
    {
        byte* storage = stackalloc byte[StackLimit];
        var buffer = new Buffer(storage, StackLimit);
        try
        {
            var value = codec.Write(ref buffer, result);
            if (reply != 0)
                ReturnNative(reply, &value);
            else
                ResolveNative(id, &value).Dispose();
        }
        finally
        {
            buffer.Dispose();
        }
    }

    internal static void Reject(ulong id, Exception error) => Fail(0, id, error);

    private static void Fail(nint reply, ulong id, Exception error)
    {
        byte* storage = stackalloc byte[StackLimit];
        var buffer = new Buffer(storage, StackLimit);
        try
        {
            if (reply == 0 && error is OperationCanceledException)
            {
                CancelNative(id).Dispose();
                return;
            }
            Slice message;
            try { message = buffer.Write(error.Message); }
            catch (Exception) { message = buffer.Write("The managed handler failed."); }
            if (reply != 0)
                ThrowNative(reply, message, null);
            else
                RejectNative(id, message, null).Dispose();
        }
        catch (Exception) { /* No managed exception may unwind through a native frame. */ }
        finally
        {
            buffer.Dispose();
        }
    }

    /// <inheritdoc cref="ISkathiHandle.EmitTo{T}"/>
    internal bool Emit<T>(string module, string eventName, T value)
    {
        if (modules is null || !modules.Modules.TryGetValue(module, out var registration)
            || !registration.Events.TryGetValue(eventName, out var declared))
            throw new ArgumentException($"Declare event '{eventName}' on native:{module} before emitting it.", nameof(eventName));
        if (declared is not SkathiCodec<T> codec)
            throw new ArgumentException($"Event '{eventName}' expects {declared.Type.Name}.", nameof(value));

        byte* storage = stackalloc byte[StackLimit];
        var buffer = new Buffer(storage, StackLimit);
        try
        {
            var data = codec.Write(ref buffer, value);
            Report report;
            try { report = EmitNative(this, buffer.Write(module), buffer.Write(eventName), &data); }
            catch (ObjectDisposedException) when (IsClosed) { return false; }
            using (report)
            {
                if (report.Status == SkathiStatus.Closed) return false;
                if (report.Status != SkathiStatus.Ok)
                    throw new SkathiException(report.Status, report.Message.Decode());
                return true;
            }
        }
        finally
        {
            buffer.Dispose();
        }
    }

    [LibraryImport(Library, EntryPoint = "skathi_return")]
    private static partial void ReturnNative(nint reply, Value* value);

    [LibraryImport(Library, EntryPoint = "skathi_throw")]
    private static partial void ThrowNative(nint reply, Slice message, Value* data);

    [LibraryImport(Library, EntryPoint = "skathi_task_resolve")]
    private static partial Report ResolveNative(ulong id, Value* value);

    [LibraryImport(Library, EntryPoint = "skathi_task_reject")]
    private static partial Report RejectNative(ulong id, Slice message, Value* data);

    [LibraryImport(Library, EntryPoint = "skathi_task_cancel")]
    private static partial Report CancelNative(ulong id);

    [LibraryImport(Library, EntryPoint = "skathi_emit_to")]
    private static partial Report EmitNative(Engine handle, Slice module, Slice eventName, Value* value);
}
