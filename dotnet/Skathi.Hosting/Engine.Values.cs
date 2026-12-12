using System.Runtime.InteropServices;
using System.Text;

namespace Skathi;

internal sealed unsafe partial class Engine
{
    internal enum Kind : uint
    {
        Missing, Null, Boolean, Number, String, Bytes, Array, Record, Integer, NativeBuffer, HostFile
    }

    [StructLayout(LayoutKind.Explicit)]
    internal struct Value
    {
        [FieldOffset(0)] internal Kind Kind;
        [FieldOffset(8)] internal int Boolean;
        [FieldOffset(8)] internal double Number;
        [FieldOffset(8)] internal ulong BufferId;
        [FieldOffset(8)] internal Slice Data;
        [FieldOffset(8)] internal Value* Items;
        [FieldOffset(8)] internal Field* Fields;
        [FieldOffset(16)] internal nuint Length;

        /// <exception cref="OverflowException">The record exceeds the maximum span length.</exception>
        internal readonly ReadOnlySpan<Field> Properties => new(Fields, checked((int)Length));
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct Field
    {
        internal Slice Key;
        internal Value Value;
    }

    // One callback owns the entire tree. Overflow blocks must never move earlier pointers.
    internal ref struct Buffer(byte* start, int capacity)
    {
        private byte* next = start;
        private int remaining = capacity;
        private void* blocks;
        private Transfer* transfers;
        internal int Depth;

        private struct Transfer
        {
            public ulong Id;
            public Transfer* Next;
        }

        internal Value Move(NativeBuffer buffer)
        {
            var transfer = Allocate<Transfer>(1);
            transfer->Id = buffer.Move();
            transfer->Next = transfers;
            transfers = transfer;
            return new Value { Kind = Kind.NativeBuffer, BufferId = transfer->Id };
        }

        /// <exception cref="ArgumentException">The value exceeds the native nesting limit.</exception>
        internal void EnterContainer()
        {
            if (Depth >= 126)
                throw new ArgumentException("Reduce array or record nesting or remove cycles from the value.");
            Depth++;
        }

        /// <exception cref="OverflowException">The table exceeds the maximum span length.</exception>
        /// <exception cref="OutOfMemoryException">The native allocation failed.</exception>
        internal T* Allocate<T>(int count) where T : unmanaged
        {
            if (count == 0) return null;
            int size = checked(count * sizeof(T) + 7) & ~7;
            if (size > remaining)
            {
                remaining = Math.Max(size, StackLimit);
                var block = (void**)NativeMemory.Alloc((nuint)remaining + (nuint)sizeof(void*));
                *block = blocks;
                blocks = block;
                next = (byte*)(block + 1);
            }
            byte* result = next;
            next += size;
            remaining -= size;
            return (T*)result;
        }

        /// <exception cref="OverflowException">The encoded string exceeds the buffer size limit.</exception>
        /// <exception cref="ArgumentException">The string cannot be represented in a UTF-8 span.</exception>
        /// <exception cref="OutOfMemoryException">The native allocation failed.</exception>
        internal Slice Write(string? text)
        {
            if (string.IsNullOrEmpty(text)) return default;
            int size = Encoding.UTF8.GetByteCount(text);
            byte* data = Allocate<byte>(size);
            Encoding.UTF8.GetBytes(text.AsSpan(), new Span<byte>(data, size));
            return new Slice(data, (nuint)size);
        }

        /// <exception cref="OverflowException">The byte span exceeds the buffer size limit.</exception>
        /// <exception cref="OutOfMemoryException">The native allocation failed.</exception>
        internal Slice Write(ReadOnlySpan<byte> bytes)
        {
            byte* data = Allocate<byte>(bytes.Length);
            bytes.CopyTo(new Span<byte>(data, bytes.Length));
            return new Slice(data, (nuint)bytes.Length);
        }

        internal void Dispose()
        {
            // A later field may have failed to encode before the engine consumed the IDs.
            while (transfers != null)
            {
                ReleaseBuffer(transfers->Id);
                transfers = transfers->Next;
            }
            while (blocks != null)
            {
                void* block = blocks;
                blocks = *(void**)block;
                NativeMemory.Free(block);
            }
        }
    }
}
