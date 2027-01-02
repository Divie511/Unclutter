# Windows developer preview

Build on Windows 11 x64 with the .NET 8 SDK, the Windows SDK and MSVC x64 build tools, and Rust for the `x86_64-pc-windows-msvc` target. The WinUI 3 project uses Windows App SDK 1.8 and builds an unpackaged application. From a Developer PowerShell for Visual Studio at the repository root:

```powershell
dotnet build .\apps\windows\Unclutter.Windows.csproj -p:Platform=x64
```

Launch `Unclutter.Windows.exe` from the build output directory printed by MSBuild. The build compiles the Rust DLL in release mode and copies it beside the app. Keep the output directory together.

Check Downloads, Screenshots, or an added location to load its review queue. Checked locations are stored in `%LOCALAPPDATA%\Unclutter\state.sqlite3`. Scans inspect direct files, skip items without sufficient identity evidence, and show warnings for locations or entries that could not be inspected. The review queue is read-only in this preview.

Run `cargo test --locked -p unclutter-platform-windows -p unclutter-ffi` on Windows to exercise file identity and the native command contract.
