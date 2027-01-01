using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class Cold
{
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CopyFileExW(string source, string destination, IntPtr progress, IntPtr data, IntPtr cancel, uint flags);

    public static void Copy(string source, string destination)
    {
        const uint FailIfExists = 1, NoBuffering = 0x1000;
        if (!CopyFileExW(source, destination, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, FailIfExists | NoBuffering))
            throw new Win32Exception();
    }

    [DllImport("ntdll.dll")]
    static extern int NtQuerySystemInformation(int kind, IntPtr buffer, int size, out int needed);

    // SYSTEM_PROCESS_INFORMATION on Windows x64. Includes faults outside the package.
    public static int HardFaults(int pid)
    {
        const int SystemProcessInformation = 5, LengthMismatch = unchecked((int)0xc0000004);
        int size = 1024 * 1024;
        while (true)
        {
            IntPtr buffer = Marshal.AllocHGlobal(size);
            try
            {
                int status = NtQuerySystemInformation(SystemProcessInformation, buffer, size, out int needed);
                if (status == LengthMismatch) { size = checked(needed + 65536); continue; }
                if (status != 0) throw new InvalidOperationException($"Process snapshot failed: {status:X}");
                for (int offset = 0; offset <= needed - 88;)
                {
                    if (Marshal.ReadInt64(buffer, offset + 80) == pid)
                        return Marshal.ReadInt32(buffer, offset + 16);
                    int next = Marshal.ReadInt32(buffer, offset);
                    if (next <= 0) break;
                    offset = checked(offset + next);
                }
                throw new InvalidOperationException($"Missing PID {pid}");
            }
            finally { Marshal.FreeHGlobal(buffer); }
        }
    }
}
