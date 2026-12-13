#define Version GetFileVersion(BinDir + "\disklens.exe")
[Setup]
AppId={{FB6A735A-6AA6-4AF8-BAB0-CF79BE480918}
AppName=DiskLens
AppVersion=1.0.0
AppPublisher=Kaushal Solanki
AppPublisherURL=https://github.com/KaushaL2707/DiskLens
AppSupportURL=https://github.com/KaushaL2707/DiskLens/issues
AppUpdatesURL=https://github.com/KaushaL2707/DiskLens/releases
VersionInfoVersion={#Version}
DefaultDirName={localappdata}\Programs\DiskLens
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableProgramGroupPage=yes
DisableWelcomePage=no
SetupIconFile=DiskLens.ico
UninstallDisplayIcon={app}\DiskLens.exe
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
OutputBaseFilename=DiskLens-Setup-x64
OutputDir={#BinDir}
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: desktopicon; Description: "Create a &desktop shortcut"

[Files]
Source: "{#BinDir}\disklens.exe"; DestName: "DiskLens.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestName: "LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\DiskLens"; Filename: "{app}\DiskLens.exe"
Name: "{userdesktop}\DiskLens"; Filename: "{app}\DiskLens.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\DiskLens.exe"; Description: "Launch DiskLens"; Flags: nowait postinstall skipifsilent
