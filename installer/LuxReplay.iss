; Inno Setup script for LuxReplay (https://jrsoftware.org/isinfo.php).
; Run "cargo build --release" first, then open this file in Inno Setup and choose Build > Compile.
; The installer is written to dist\LuxReplay-Setup-<version>.exe

#define MyAppName "LuxReplay"
#define MyAppPublisher "LucidLuxxx"
#define MyAppURL "https://github.com/LucidLuxxx/LuxReplay"
#define MyAppExeName "LuxReplay.exe"
; Everything that gets installed. Paths are relative to this file.
#define Release "..\target\release"
; Comes from the exe, so it only has to be changed in Cargo.toml.
#define MyAppVersion GetStringFileInfo(AddBackslash(SourcePath) + Release + "\" + MyAppExeName, "ProductVersion")
#if MyAppVersion == ""
  #error LuxReplay.exe was not found. Run "cargo build --release" first.
#endif

[Setup]
; NEVER change the AppId: it is how Windows knows that a new installer is an upgrade of the old one.
AppId={{F59DA68E-D89A-43E0-8770-613E07B3DE57}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={autopf}\{#MyAppName}
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 version 2004
MinVersion=10.0.19041
DisableProgramGroupPage=yes
; Shown once. FFmpeg has the same licence (GPL v3), and its copy is installed next to this one.
LicenseFile={#Release}\LICENSE.txt
; For the current user, without an administrator prompt; the user can choose "for all users" instead.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
; We stop LuxReplay ourselves (see [Code]), so Windows doesn't have to ask about it.
CloseApplications=no
RestartApplications=no
OutputDir=..\dist
OutputBaseFilename={#MyAppName}-Setup-{#MyAppVersion}
SetupIconFile=..\assets\icon.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern dynamic

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; Libraries of an older FFmpeg carry another number in their name and would stay behind.
Type: files; Name: "{app}\avcodec-*.dll"
Type: files; Name: "{app}\avformat-*.dll"
Type: files; Name: "{app}\avutil-*.dll"
Type: files; Name: "{app}\swresample-*.dll"

[Files]
Source: "{#Release}\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Release}\avcodec-63.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Release}\avformat-63.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Release}\avutil-61.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Release}\swresample-7.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Release}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Release}\FFmpeg-LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Remove the "start with Windows" task if the user had switched it on in Settings.
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""LuxReplay"" /F"; Flags: runhidden; RunOnceId: "RemoveStartupTask"

[Code]
// LuxReplay lives in the tray, so a running copy would keep LuxReplay.exe locked.
procedure StopLuxReplay;
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM LuxReplay.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopLuxReplay;
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    StopLuxReplay;
  if CurUninstallStep = usPostUninstall then
  begin
    // Settings are small, so keep them by default; saved clips are never touched either way.
    if not UninstallSilent then
      if MsgBox('Also delete your LuxReplay settings?' + #13#10 + '(Your saved clips are not deleted.)',
                mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(ExpandConstant('{userappdata}\LuxReplay'), True, True, True);
  end;
end;
