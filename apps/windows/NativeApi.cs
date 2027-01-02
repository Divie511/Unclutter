using System.Runtime.InteropServices;
using System.Text.Json;

namespace Unclutter.Windows;

internal sealed class NativeApi
{
    private const uint Version = 1;
    private static readonly Lazy<uint> NativeVersion = new(AbiVersion);
    private static readonly JsonSerializerOptions Json = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower
    };

    [StructLayout(LayoutKind.Sequential)]
    private struct Buffer
    {
        public nint Data;
        public nuint Length;
    }

    [DefaultDllImportSearchPaths(DllImportSearchPath.AssemblyDirectory | DllImportSearchPath.SafeDirectories)]
    [DllImport("unclutter_ffi", EntryPoint = "unclutter_abi_version",
        CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    private static extern uint AbiVersion();

    [DefaultDllImportSearchPaths(DllImportSearchPath.AssemblyDirectory | DllImportSearchPath.SafeDirectories)]
    [DllImport("unclutter_ffi", EntryPoint = "unclutter_execute",
        CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    private static extern Buffer Execute([In] byte[] data, nuint length);

    [DefaultDllImportSearchPaths(DllImportSearchPath.AssemblyDirectory | DllImportSearchPath.SafeDirectories)]
    [DllImport("unclutter_ffi", EntryPoint = "unclutter_buffer_free",
        CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    private static extern void Free(Buffer buffer);

    public string DatabasePath { get; }

    public NativeApi()
    {
        var root = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        if (string.IsNullOrEmpty(root))
            throw new IOException("Windows did not provide a local app data folder.");
        var directory = Path.Combine(root, "Unclutter");
        Directory.CreateDirectory(directory);
        DatabasePath = Path.Combine(directory, "state.sqlite3");
    }

    public T Call<T>(object command)
    {
        if (NativeVersion.Value != Version)
            throw new InvalidDataException("The Unclutter DLL uses an incompatible interface version.");

        var input = JsonSerializer.SerializeToUtf8Bytes(new { version = Version, command }, Json);
        var buffer = Execute(input, (nuint)input.Length);
        byte[] bytes;
        try
        {
            if (buffer.Data == 0 || buffer.Length == 0)
                throw new InvalidDataException("The Unclutter DLL returned an empty response.");
            bytes = new byte[checked((int)buffer.Length)];
            Marshal.Copy(buffer.Data, bytes, 0, bytes.Length);
        }
        finally
        {
            Free(buffer);
        }

        using var reply = JsonDocument.Parse(bytes);
        var root = reply.RootElement;
        if (root.GetProperty("version").GetUInt32() != Version)
            throw new InvalidDataException("The response version does not match the app.");
        if (!root.GetProperty("ok").GetBoolean())
            throw new InvalidOperationException(root.GetProperty("error").GetProperty("message").GetString());
        return root.GetProperty("result").Deserialize<T>(Json)!;
    }
}
