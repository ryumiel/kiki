using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Net.Sockets;
using System.Runtime.InteropServices;

public static class WindowsTcpListeners
{
    public sealed class Listener
    {
        public int LocalPort { get; set; }
        public uint OwningProcess { get; set; }
    }

    // MIB_TCPROW_OWNER_PID and MIB_TCP6ROW_OWNER_PID from tcpmib.h.
    [StructLayout(LayoutKind.Sequential)]
    private struct Tcp4Row
    {
        public uint State, LocalAddress, LocalPort, RemoteAddress, RemotePort, OwningPid;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Tcp6Row
    {
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)] public byte[] LocalAddress;
        public uint LocalScope, LocalPort;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)] public byte[] RemoteAddress;
        public uint RemoteScope, RemotePort, State, OwningPid;
    }

    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [DllImport("iphlpapi.dll", ExactSpelling = true)]
    private static extern int GetExtendedTcpTable(
        [Out] byte[] buffer, ref int size, bool sort, int family, int tableClass, uint reserved);

    public static Listener[] Read(int[] ports)
    {
        var listeners = new List<Listener>();
        ReadFamily(AddressFamily.InterNetwork, typeof(Tcp4Row), ports, listeners);
        ReadFamily(AddressFamily.InterNetworkV6, typeof(Tcp6Row), ports, listeners);
        return listeners.ToArray();
    }

    private static void ReadFamily(AddressFamily family, Type row, int[] ports, List<Listener> listeners)
    {
        const int ownerPidListener = 3; // TCP_TABLE_OWNER_PID_LISTENER
        const int insufficientBuffer = 122;
        byte[] buffer = null;
        int size = 0;
        while (true)
        {
            int status = GetExtendedTcpTable(buffer, ref size, false, (int)family, ownerPidListener, 0);
            if (status == 0) break;
            if (status != insufficientBuffer) throw new Win32Exception(status);
            buffer = new byte[size]; // The table can grow between the sizing call and the read.
        }

        int count = BitConverter.ToInt32(buffer, 0);
        int stride = Marshal.SizeOf(row);
        if (count < 0 || count > (buffer.Length - sizeof(int)) / stride)
            throw new InvalidOperationException("Invalid TCP listener table length");
        int portOffset = Marshal.OffsetOf(row, "LocalPort").ToInt32();
        int pidOffset = Marshal.OffsetOf(row, "OwningPid").ToInt32();
        for (int i = 0; i < count; i++)
        {
            int offset = sizeof(int) + i * stride;
            // The first two bytes of dwLocalPort hold the port in network byte order.
            int port = buffer[offset + portOffset] * 256 + buffer[offset + portOffset + 1];
            if (Array.IndexOf(ports, port) >= 0)
            {
                listeners.Add(new Listener {
                    LocalPort = port,
                    OwningProcess = BitConverter.ToUInt32(buffer, offset + pidOffset)
                });
            }
        }
    }
}
