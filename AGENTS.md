# Windows executable

After changing ImageSort's build inputs on Windows, build the release version from the repository root and refresh `imagesort.exe` in that same folder. Use the same steps when asked for an up-to-date executable.

```powershell
cargo build --release --locked --manifest-path Source/Cargo.toml
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Copy-Item -LiteralPath Source/target/release/imagesort.exe -Destination imagesort.exe -Force
```

Use the toolchain described in `README.md`. The executable in the repository root is a local build artifact covered by `.gitignore`.

If MSVC reports `C1902` during CMake's compiler check, retry from a Visual Studio Developer PowerShell with `CMAKE_GENERATOR=Ninja` and `_CL_=/Z7`. A temporary CMake toolchain file can set `CMAKE_TRY_COMPILE_CONFIGURATION` to `Release` for the probe. For Windows x64, keep TurboJPEG's `WITH_CRT_DLL` set to `OFF` to match Cargo's static CRT setting.

# Knowledge graph

If `graphify-out/graph.json` exists, use it first for architecture questions, cross-module dependencies, and tracing call or data flow when it can narrow the search. Check relevant findings against the current source, especially after code changes. For a known file or a simple symbol lookup, go straight to the source. Refresh the graph when explicitly requested or when stale or missing coverage makes a refresh worthwhile for the task.
