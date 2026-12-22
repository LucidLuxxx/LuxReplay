; Inno Setup script for LuxReplay  (https://jrsoftware.org/isinfo.php, needs Inno Setup 6.3 or newer)
;
; Normally you don't run this directly: installer\build-installer.bat builds the exe, works out the
; version from Cargo.toml and calls the Inno compiler for you. The finished installer is written to
; dist\LuxReplay-Setup-<version>.exe

#ifndef AppVersion
  #define AppVersion "1.0.0"
#endif

[Setup]
; Unique id that lets Windows (and future installers) recognise this app. NEVER change it once
; you've published an installer, or updates will install side by side instead of upgrading.
AppId={{F59DA68E-D89A-43E0-8770-613E07B3DE57}
AppName=LuxReplay
AppVersion={#AppVersion}
; TODO: put your name or GitHub username here and your repository address below.
AppPublisher=LuxReplay
AppPublisherURL=https://github.com/YOUR-USERNAME/luxreplay
AppSupportURL=https://github.com/YOUR-USERNAME/luxreplay/issues
AppUpdatesURL=https://github.com/YOUR-USERNAME/luxreplay/releases

; Per-user install by default: no administrator prompt, goes to %LOCALAPPDATA%\Programs\LuxReplay.
; The user can still choose "for all users" in a dialog at the start, which asks for admin rights.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
DefaultDirName={autopf}\LuxReplay
DefaultGroupName=LuxReplay
DisableProgramGroupPage=yes
UsePreviousAppDir=yes

ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041

SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\LuxReplay.exe
UninstallDisplayName=LuxReplay
OutputDir=..\dist
OutputBaseFilename=LuxReplay-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

; We stop LuxReplay ourselves (see [Code]); don't let Windows' Restart Manager ask the user about it.
CloseApplications=no
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; Flags: unchecked

[Files]
Source: "..\target\release\LuxReplay.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\LuxReplay"; Filename: "{app}\LuxReplay.exe"
Name: "{autodesktop}\LuxReplay"; Filename: "{app}\LuxReplay.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\LuxReplay.exe"; Description: "Start LuxReplay now"; Flags: nowait postinstall skipifsilent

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
