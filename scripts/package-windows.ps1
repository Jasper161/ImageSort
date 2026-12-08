param(
    [string]$Executable = 'Source/target/release/imagesort.exe',
    [string]$OutputDirectory = 'Source/target/windows-dist',
    [string]$Version,
    [string]$InnoCompiler = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    [string]$SigningThumbprint,
    [string]$LicenseDirectory
)

$ErrorActionPreference = 'Stop'
if (!$Version) {
    $packageId = cargo pkgid --locked --manifest-path Source/Cargo.toml
    if ($LASTEXITCODE -ne 0) { throw 'Could not read the Cargo package version' }
    $Version = ($packageId -split '[@#]')[-1]
}
if ($Version -notmatch '^(\d+\.\d+\.\d+)(?:[-+][0-9A-Za-z.+-]+)?$') {
    throw "Invalid ImageSort version: $Version"
}
$numericVersion = $Matches[1]
$sourceExe = (Resolve-Path -LiteralPath $Executable).Path
$compilerExe = (Resolve-Path -LiteralPath $InnoCompiler).Path
$installerScript = Join-Path $PSScriptRoot '../Source/assets/windows/ImageSort.iss'
$output = (New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
$portableExe = Join-Path $output 'imagesort.exe'
$setupExe = Join-Path $output "ImageSort-$Version-windows-x64-setup.exe"
$portableZip = Join-Path $output "ImageSort-$Version-windows-x64-portable.zip"
$licenses = Join-Path $output 'Licenses'
if ($LicenseDirectory) {
    $licenseSource = (Resolve-Path -LiteralPath $LicenseDirectory).Path
} else {
    python "$PSScriptRoot/package-licenses.py" x86_64-pc-windows-msvc $licenses
    if ($LASTEXITCODE -ne 0) { throw 'Could not collect ImageSort license notices' }
    $licenseSource = $licenses
}
foreach ($notice in 'ImageSort-LICENSE.txt', 'Dependencies.html', 'Third-party.txt', 'Upstream-notices.txt', 'Rawler-LICENSE.txt', 'Inter-OFL.txt') {
    if (!(Test-Path -LiteralPath (Join-Path $licenseSource $notice) -PathType Leaf)) {
        throw "Missing package license notice: $notice"
    }
}
if ($licenseSource -ne $licenses) {
    [void](New-Item -ItemType Directory -Force -Path $licenses)
    Get-ChildItem -LiteralPath $licenseSource -File | Copy-Item -Destination $licenses -Force
}

function Sign-Executable([string]$Path) {
    signtool sign /sha1 $SigningThumbprint /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 $Path
    if ($LASTEXITCODE -ne 0) { throw "Authenticode signing failed: $Path" }
    signtool verify /pa /v /tw $Path
    if ($LASTEXITCODE -ne 0) { throw "Authenticode verification failed: $Path" }
}

Copy-Item -LiteralPath $sourceExe -Destination $portableExe -Force
if ($SigningThumbprint) { Sign-Executable $portableExe }
& $compilerExe "/DAppExecutable=$portableExe" "/DLicenseDirectory=$licenses" `
    "/DAppVersion=$Version" "/DNumericVersion=$numericVersion" "/O$output" $installerScript
if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $setupExe -PathType Leaf)) {
    throw 'Inno Setup did not build the installer'
}
if ($SigningThumbprint) { Sign-Executable $setupExe }
Compress-Archive -LiteralPath @($portableExe, $licenses) -DestinationPath $portableZip -Force
