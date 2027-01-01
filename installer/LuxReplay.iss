; Inno Setup 7 script for LuxReplay (https://jrsoftware.org/isinfo.php).
; Run "cargo build --release" first, then open this file in Inno Setup and choose Build > Compile.
; The installer is written to dist\LuxReplay-Setup-<version>.exe
;
; "ISCC /DTest LuxReplay.iss" makes one to try out next to an installed LuxReplay: with another name, and it doesn't
; touch a running copy, the settings or the start with Windows.

#define MyAppPublisher "LucidLuxxx"
#define MyAppURL "https://github.com/LucidLuxxx/LuxReplay"
#define MyAppExeName "LuxReplay.exe"
; Paths are relative to this file.
#define Release "..\target\release"
; Comes from the exe, so it only has to be changed in Cargo.toml.
#define MyAppVersion GetStringFileInfo(AddBackslash(SourcePath) + Release + "\" + MyAppExeName, "ProductVersion")
#if MyAppVersion == ""
  #error LuxReplay.exe was not found. Run "cargo build --release" first.
#endif
#ifdef Test
  #define MyAppName "LuxReplay Test"
#else
  #define MyAppName "LuxReplay"
#endif

[Setup]
; NEVER change the AppId: it is how Windows knows that a new installer is an upgrade of the old one.
#ifdef Test
AppId=LuxReplayTest
#else
AppId={{F59DA68E-D89A-43E0-8770-613E07B3DE57}
#endif
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}/issues
AppUpdatesURL={#MyAppURL}/releases
; Only for the current user: LuxReplay downloads OBS into its own folder, so it must be able to write there. In Program
; Files it can't.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\{#MyAppName}
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 10 version 2004
MinVersion=10.0.19041
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
; LuxReplay is stopped in [Code], so Windows doesn't have to ask about it.
CloseApplications=no
RestartApplications=no
OutputDir=..\dist
OutputBaseFilename={#StringChange(MyAppName, " ", "-")}-Setup-{#MyAppVersion}
SetupIconFile=..\assets\icon.ico
; For the presets' file type.
ChangesAssociations=yes
Compression=lzma2
SolidCompression=yes
WizardStyle=modern dynamic

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; What version 1 installed and version 2 doesn't use.
Type: files; Name: "{app}\avcodec-63.dll"
Type: files; Name: "{app}\avformat-63.dll"
Type: files; Name: "{app}\avutil-61.dll"
Type: files; Name: "{app}\swresample-7.dll"
Type: files; Name: "{app}\FFmpeg-LICENSE.txt"

[Files]
Source: "{#Release}\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\docs\LuxReplay-Manual.pdf"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{autoprograms}\{#MyAppName} Manual"; Filename: "{app}\LuxReplay-Manual.pdf"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

#ifndef Test
[Registry]
; A double click on a preset adds it; see src/preset.rs.
Root: HKCU; Subkey: "Software\Classes\.lrp"; ValueType: string; ValueData: "LuxReplay.Preset"; Flags: uninsdeletevalue uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Classes\LuxReplay.Preset"; ValueType: string; ValueData: "LuxReplay preset"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\LuxReplay.Preset\DefaultIcon"; ValueType: string; ValueData: "{app}\{#MyAppExeName},0"
Root: HKCU; Subkey: "Software\Classes\LuxReplay.Preset\shell\open\command"; ValueType: string; ValueData: """{app}\{#MyAppExeName}"" ""%1"""
; "Start with Windows" is switched on in LuxReplay itself. It must not stay behind.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "LuxReplay"; Flags: dontcreatekey uninsdeletevalue
#endif

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; What LuxReplay has downloaded: OBS, and the overlay's measuring tools. Everything by its name, in case the folder holds
; something else as well.
Type: filesandordirs; Name: "{app}\obs-plugins"
Type: filesandordirs; Name: "{app}\obs-download"
Type: filesandordirs; Name: "{app}\overlay-tools"
Type: filesandordirs; Name: "{app}\data\libobs"
Type: filesandordirs; Name: "{app}\data\obs-plugins"
Type: dirifempty; Name: "{app}\data"
Type: files; Name: "{app}\obs.dll"
Type: files; Name: "{app}\obs-runtime.txt"
Type: files; Name: "{app}\obs-*.exe"
Type: files; Name: "{app}\libobs-*.dll"
Type: files; Name: "{app}\libx264-*.dll"
Type: files; Name: "{app}\avcodec-*.dll"
Type: files; Name: "{app}\avdevice-*.dll"
Type: files; Name: "{app}\avfilter-*.dll"
Type: files; Name: "{app}\avformat-*.dll"
Type: files; Name: "{app}\avutil-*.dll"
Type: files; Name: "{app}\swresample-*.dll"
Type: files; Name: "{app}\swscale-*.dll"
Type: files; Name: "{app}\libcurl.dll"
Type: files; Name: "{app}\librist.dll"
Type: files; Name: "{app}\srt.dll"
Type: files; Name: "{app}\w32-pthreads.dll"
Type: files; Name: "{app}\zlib.dll"
Type: dirifempty; Name: "{app}"

[Code]
#ifndef Test
const
  // Exit, as from the menu of the tray icon; see src/tray.rs.
  WM_ORDER = $8003;
  ORDER_EXIT = 6;

// LuxReplay lives in the tray, so a running copy would keep its files locked.
procedure StopLuxReplay;
var
  Tray: HWND;
  ResultCode, I: Integer;
begin
  Tray := FindWindowByClassName('LuxReplayTray');
  if Tray <> 0 then
  begin
    PostMessage(Tray, WM_ORDER, ORDER_EXIT, 0);
    for I := 1 to 50 do
    begin
      if FindWindowByClassName('LuxReplayTray') = 0 then
        Break;
      Sleep(100);
    end;
    // The recorder, the window and the overlay's helper end right after it.
    Sleep(1500);
  end;
  // Version 1, or one that doesn't answer.
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM LuxReplay.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

// Version 1 started with Windows through a task. Version 2 has an entry in the registry instead, as autostart.rs writes it.
procedure TakeOverStartup;
var
  ResultCode: Integer;
begin
  if Exec(ExpandConstant('{sys}\schtasks.exe'), '/Query /TN "LuxReplay"', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) and (ResultCode = 0) then
    if Exec(ExpandConstant('{sys}\schtasks.exe'), '/Delete /TN "LuxReplay" /F', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) and (ResultCode = 0) then
      RegWriteStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'LuxReplay', ExpandConstant('"{app}\{#MyAppExeName}"'));
end;
#endif

// The 64-bit one. Setup is a 32-bit program, for which Windows swaps {sys} for the folder with the 32-bit files, so that
// one says nothing about it. Sysnative is the real one.
function HasRuntime: Boolean;
var
  Installed: Cardinal;
  Dir: String;
begin
  Dir := ExpandConstant('{win}\Sysnative\');
  Result := (RegQueryDWordValue(HKLM64, 'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64', 'Installed', Installed) and (Installed = 1))
    or (FileExists(Dir + 'msvcp140.dll') and FileExists(Dir + 'vcruntime140.dll') and FileExists(Dir + 'vcruntime140_1.dll'));
end;

// OBS needs it. Most PCs have it from a game or another program.
procedure CheckRuntime;
var
  ErrorCode: Integer;
begin
  if HasRuntime then
    Exit;
  if SuppressibleMsgBox('LuxReplay needs the Microsoft Visual C++ Redistributable, which this PC doesn''t have yet.' + #13#10#13#10 + 'Download it from Microsoft now? Install it before you start LuxReplay.', mbConfirmation, MB_YESNO, IDNO) = IDYES then
    ShellExec('open', 'https://aka.ms/vs/17/release/vc_redist.x64.exe', '', '', SW_SHOWNORMAL, ewNoWait, ErrorCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
#ifndef Test
  StopLuxReplay;
#endif
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
#ifndef Test
    TakeOverStartup;
#endif
    CheckRuntime;
  end;
end;

#ifndef Test
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    StopLuxReplay;
  // Settings are kept unless the user says otherwise. Replays are never touched.
  if (CurUninstallStep = usPostUninstall) and not UninstallSilent then
    if MsgBox('Also delete your LuxReplay settings?' + #13#10 + '(Your saved replays are not deleted.)', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      DelTree(ExpandConstant('{userappdata}\LuxReplay'), True, True, True);
end;
#endif
