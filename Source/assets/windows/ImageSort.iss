[Setup]
AppId={{E45572A8-BB0C-4D43-9E9B-9B9E922D1A83}
AppName=ImageSort
AppVersion={#AppVersion}
VersionInfoVersion={#NumericVersion}
VersionInfoProductTextVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\ImageSort
DefaultGroupName=ImageSort
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0
DisableProgramGroupPage=yes
SetupIconFile=..\imagesort.ico
UninstallDisplayIcon={app}\imagesort.exe
Compression=lzma2
SolidCompression=yes
OutputBaseFilename=ImageSort-{#AppVersion}-windows-x64-setup

[Files]
Source: "{#AppExecutable}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#LicenseDirectory}\*"; DestDir: "{app}\Licenses"; Flags: ignoreversion

[Icons]
Name: "{group}\ImageSort"; Filename: "{app}\imagesort.exe"; WorkingDir: "{app}"
