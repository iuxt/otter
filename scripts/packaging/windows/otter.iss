#ifndef AppSource
  #define AppSource AddBackslash(SourcePath) + "..\..\..\target\dist"
#endif
#ifndef AppVersion
  #define AppVersion GetStringFileInfo(AddBackslash(AppSource) + "otter.exe", "ProductVersion")
#endif

[Setup]
AppId={{A790FE33-9725-4EF2-9B3A-C40C36A96F21}
AppName=Otter
AppVersion={#AppVersion}
AppPublisher=iuxt
AppPublisherURL=https://otter.babudiu.com
AppSupportURL=https://github.com/iuxt/otter/issues
DefaultDirName={localappdata}\Programs\Otter
DisableDirPage=no
DisableProgramGroupPage=yes
DisableWelcomePage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=..\..\..\dist\windows
OutputBaseFilename=otter-{#AppVersion}-windows-x64-setup
SetupIconFile=..\..\..\assets\branding\app-icon.ico
UninstallDisplayIcon={app}\otter.exe
WizardStyle=modern light
WizardSmallImageFile=wizard-logo.bmp
WizardSmallImageBackColor=$FFFFFF
WizardImageStretch=no
WizardSizePercent=105,105
Compression=lzma2
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
ChangesAssociations=yes
SetupLogging=yes
#ifdef Signed
SignTool=otter
SignedUninstaller=yes
SignedUninstallerDir={#AppSource}
#endif

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Messages]
SelectDirLabel3=Choose an install folder. Your notes are stored separately.
SelectTasksLabel2=Make Otter easier to reach.
FinishedLabel=Otter is ready. A quiet place for your notes.

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#AppSource}\otter.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#AppSource}\vcruntime140.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\..\LICENSE"; DestDir: "{app}"
Source: "..\..\..\THIRD_PARTY.md"; DestDir: "{app}"
Source: "..\..\..\assets\licenses\*"; DestDir: "{app}\licenses"; Flags: recursesubdirs createallsubdirs

[Icons]
Name: "{userprograms}\Otter"; Filename: "{app}\otter.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\Otter"; Filename: "{app}\otter.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\otter.exe"; Description: "Launch Otter"; Flags: nowait postinstall skipifsilent

[Code]
procedure InitializeWizard;
begin
  WizardForm.Caption := 'Otter';
end;
