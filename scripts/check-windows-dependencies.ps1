param([string]$Executable = 'Source/target/release/imagesort.exe')

$ErrorActionPreference = 'Stop'
$binary = (Resolve-Path -LiteralPath $Executable).Path
$dump = dumpbin /headers /imports $binary
if ($LASTEXITCODE -ne 0 -or !($dump -match '^\s+8664 machine \(x64\)')) {
    throw "Expected an x64 Windows executable: $binary"
}

# /imports lists both normal and delay-load PE imports.
$imports = @($dump | Where-Object { $_ -match '^\s{4}[\w.-]+\.dll\s*$' } | ForEach-Object Trim | Sort-Object -Unique)
if (!$imports.Count) { throw "Could not read the PE import table: $binary" }
$imports | Write-Output
$runtime = $imports -match '^(vcruntime|msvcp|msvcr|concrt|vcomp|vcamp|vccorlib|ucrtbase|api-ms-win-crt-)'
if ($runtime) { throw "Dynamic MSVC runtime imports: $($runtime -join ', ')" }
$nonSystem = $imports | Where-Object {
    $_ -notmatch '^(api|ext)-ms-win-' -and !(Test-Path -LiteralPath (Join-Path $env:SystemRoot "System32/$_"))
}
if ($nonSystem) { throw "Non-system DLL imports: $($nonSystem -join ', ')" }
