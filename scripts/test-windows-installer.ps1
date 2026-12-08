param(
    [Parameter(Mandatory)][string]$BaselineSetup,
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Standalone,
    [Parameter(Mandatory)][string]$Fixture,
    [switch]$Headless,
    [switch]$RequireNoRedistributable
)

$ErrorActionPreference = 'Stop'
if ([Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') {
    throw 'The Windows installer test requires Windows x64'
}
$runtimeFiles = foreach ($directory in 'System32', 'SysWOW64') {
    Get-ChildItem (Join-Path $env:SystemRoot "$directory/*") -File -Include 'vcruntime140*.dll', 'msvcp140*.dll' -Name
}
$runtimeKeys = @(
    'HKLM:\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64'
    'HKLM:\SOFTWARE\WOW6432Node\Microsoft\VisualStudio\14.0\VC\Runtimes\x86'
) | Where-Object { (Get-ItemPropertyValue -LiteralPath $_ -Name Installed -ErrorAction SilentlyContinue) -eq 1 }
if ($runtimeFiles -or $runtimeKeys) {
    if ($RequireNoRedistributable) { throw 'A Visual C++ Redistributable is present on this system' }
    Write-Output 'Visual C++ runtime detected. The PE import check is the dependency evidence for this run.'
} else {
    Write-Output 'No Visual C++ v14 runtime detected in the system directories or registry.'
}

$app = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs/ImageSort'
$exe = Join-Path $app 'imagesort.exe'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'ImageSort/ImageSort.lnk'
$state = Join-Path $env:LOCALAPPDATA 'ImageSort'
$journal = Join-Path $state 'import.sqlite3'
$registration = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{E45572A8-BB0C-4D43-9E9B-9B9E922D1A83}_is1'
$uninstallKey = "HKCU:\$registration"
$machineKey = "HKLM:\$registration"
foreach ($path in @($app, $shortcut, $state, $uninstallKey, $machineKey)) {
    if (Test-Path -LiteralPath $path) { throw "Installer test needs a clean profile: $path already exists" }
}
$work = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) "imagesort-installer-$([guid]::NewGuid())")
$baseline = (Resolve-Path -LiteralPath $BaselineSetup).Path
$candidate = (Resolve-Path -LiteralPath $Setup).Path
$portable = (Resolve-Path -LiteralPath $Standalone).Path
$seed = (Resolve-Path -LiteralPath $Fixture).Path
$photo = Join-Path $work.FullName 'photos/JPEG/camera.JPG'
$shell = New-Object -ComObject WScript.Shell

function Invoke-Checked([string]$Path, [string]$Arguments) {
    $start = @{ FilePath = $Path; PassThru = $true; Wait = $true; WindowStyle = 'Hidden' }
    if ($Arguments) { $start.ArgumentList = $Arguments }
    $process = Start-Process @start
    if ($process.ExitCode -ne 0) { throw "$Path exited with code $($process.ExitCode)" }
}

function Install-Package([string]$Path, [string]$Phase) {
    $log = Join-Path $work.FullName "$Phase.log"
    try {
        Invoke-Checked $Path "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$log`""
    } catch {
        if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log | Write-Host }
        throw
    }
    if (!(Test-Path -LiteralPath $exe) -or !(Test-Path -LiteralPath $shortcut) -or
        !(Test-Path -LiteralPath $uninstallKey) -or (Test-Path -LiteralPath $machineKey)) {
        throw 'Missing per-user executable, Start menu shortcut, or uninstall registration'
    }
    if ($shell.CreateShortcut($shortcut).TargetPath -ne $exe) { throw 'Wrong Start menu target' }
}

function Test-Launch {
    Invoke-Checked $exe '--check-installation'
    if ($Headless) { return }

    # Launch the actual Start menu shortcut on an interactive Windows desktop.
    Start-Process -FilePath $shortcut
    $deadline = (Get-Date).AddSeconds(30)
    $running = $null
    try {
        do {
            $running = Get-Process imagesort -ErrorAction SilentlyContinue |
                Where-Object Path -eq $exe | Select-Object -First 1
            if ($running -and $running.MainWindowHandle -ne 0) { return }
            Start-Sleep -Milliseconds 250
        } while ((Get-Date) -lt $deadline)
        throw 'ImageSort did not open a window from the Start menu shortcut'
    } finally {
        if ($running -and !$running.HasExited) {
            if (!$running.CloseMainWindow() -or !$running.WaitForExit(5000)) { $running.Kill() }
            $running.WaitForExit()
        }
    }
}

function Assert-Preserved([string]$ExpectedJournal, [string]$ExpectedPhoto) {
    if ((Get-FileHash -LiteralPath $journal).Hash -ne $ExpectedJournal -or
        (Get-FileHash -LiteralPath $photo).Hash -ne $ExpectedPhoto) {
        throw 'Installer operation changed settings, import history, or the imported photo'
    }
}

Install-Package $baseline 'install'
$oldVersion = Get-ItemPropertyValue -LiteralPath $uninstallKey -Name DisplayVersion
$oldHash = (Get-FileHash -LiteralPath $exe).Hash
Test-Launch

Get-ChildItem -LiteralPath (Join-Path $seed 'state') -File | Copy-Item -Destination $state
Copy-Item -LiteralPath (Join-Path $seed 'photos') -Destination $work.FullName -Recurse
$photoHash = (Get-FileHash -LiteralPath $photo).Hash
$journalHash = (Get-FileHash -LiteralPath $journal).Hash

Install-Package $candidate 'update'
$newVersion = Get-ItemPropertyValue -LiteralPath $uninstallKey -Name DisplayVersion
$newHash = (Get-FileHash -LiteralPath $exe).Hash
if ($oldVersion -ne '0.0.0' -or $newVersion -ne (Get-Item -LiteralPath $candidate).VersionInfo.ProductVersion.Trim() -or
    $oldVersion -eq $newVersion -or $oldHash -eq $newHash -or $newHash -ne (Get-FileHash -LiteralPath $portable).Hash) {
    throw 'Update did not replace the executable and register the new version'
}
$portableZip = Join-Path (Split-Path -Parent $portable) "ImageSort-$newVersion-windows-x64-portable.zip"
$portableFolder = Join-Path $work.FullName 'portable'
Expand-Archive -LiteralPath $portableZip -DestinationPath $portableFolder
if ((Get-FileHash -LiteralPath (Join-Path $portableFolder 'imagesort.exe')).Hash -ne $newHash) {
    throw 'The portable ZIP contains a different executable from the installer'
}
$portableLicenses = Join-Path $portableFolder 'Licenses'
foreach ($notice in 'ImageSort-LICENSE.txt', 'Dependencies.html', 'Third-party.txt', 'Upstream-notices.txt', 'Rawler-LICENSE.txt', 'Inter-OFL.txt') {
    if (!(Test-Path -LiteralPath (Join-Path $portableLicenses $notice) -PathType Leaf)) {
        throw "The portable ZIP is missing $notice"
    }
}
foreach ($notice in Get-ChildItem -LiteralPath $portableLicenses -File) {
    $installed = Join-Path $app "Licenses/$($notice.Name)"
    if ((Get-FileHash -LiteralPath $installed).Hash -ne (Get-FileHash -LiteralPath $notice.FullName).Hash) {
        throw "The installed license notice differs from the portable ZIP: $($notice.Name)"
    }
}
Assert-Preserved $journalHash $photoHash
Test-Launch
Invoke-Checked (Join-Path $portableFolder 'imagesort.exe') '--check-installation'

# Take a fresh snapshot after application launches and before uninstalling.
$journalHash = (Get-FileHash -LiteralPath $journal).Hash
$uninstaller = (Get-ItemPropertyValue -LiteralPath $uninstallKey -Name UninstallString).Trim('"')
Invoke-Checked $uninstaller '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART'
foreach ($path in @($exe, $shortcut, $uninstallKey)) {
    if (Test-Path -LiteralPath $path) { throw "Uninstall left this installation entry: $path" }
}
Assert-Preserved $journalHash $photoHash
Write-Output 'Install, launch, update and uninstall passed. Settings, journal and imported photo were preserved.'
