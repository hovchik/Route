; Setup program for Windows. Build Skiff first: cargo build --release
; Another place for the program: ISCC /DExe=path\skiff.exe
#ifndef Exe
  #define Exe "..\target\release\skiff.exe"
#endif
#define Version ReadIni(SourcePath + "..\Cargo.toml", "package", "version")

[Setup]
AppId={{6E0B2B0C-5B0C-4B57-9D0E-3C1C7F1D5A42}
AppName=Skiff
AppVersion={#Version}
AppPublisherURL=https://github.com/hovchik/Route
DefaultDirName={autopf}\Skiff
DisableProgramGroupPage=yes
; For the current user only: macros and their schedules belong to one user too.
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
WizardStyle=modern
SetupIconFile=skiff.ico
UninstallDisplayIcon={app}\skiff.exe
OutputDir=..\dist
OutputBaseFilename=skiff-setup-{#Version}

[Tasks]
Name: desktop; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Exe}"; DestDir: "{app}"; DestName: "skiff.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"

[Icons]
Name: "{autoprograms}\Skiff"; Filename: "{app}\skiff.exe"
Name: "{autodesktop}\Skiff"; Filename: "{app}\skiff.exe"; Tasks: desktop

[Run]
Filename: "{app}\skiff.exe"; Description: "{cm:LaunchProgram,Skiff}"; Flags: nowait postinstall skipifsilent

[Code]
const
  RuntimeKey = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';

function HasRuntime: Boolean;
var
  V: String;
begin
  Result := (RegQueryStringValue(HKLM32, 'SOFTWARE\' + RuntimeKey, 'pv', V) or RegQueryStringValue(HKCU, 'Software\' + RuntimeKey, 'pv', V))
    and (V <> '') and (V <> '0.0.0.0');
end;

procedure CurStepChanged(Step: TSetupStep);
var
  Code: Integer;
begin
  if (Step = ssPostInstall) and not HasRuntime then
  begin
    Log('WebView2 Runtime not found');
    if SuppressibleMsgBox('Skiff needs the Microsoft Edge WebView2 Runtime, which is not on this PC.' + #13#10#13#10 +
      'Open Microsoft''s download page?', mbConfirmation, MB_YESNO, IDNO) = IDYES then
      ShellExec('open', 'https://developer.microsoft.com/microsoft-edge/webview2/', '', '', SW_SHOWNORMAL, ewNoWait, Code);
  end;
end;

{ Schedules that start this copy would fail from now on. Those of another copy stay. }
procedure RemoveSchedules;
var
  Code: Integer;
  Exe: String;
begin
  Exe := ExpandConstant('{app}\skiff.exe');
  StringChangeEx(Exe, '''', '''''', True);
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -Command "Get-ScheduledTask -TaskPath ''\Skiff\'' -ErrorAction SilentlyContinue | ' +
    'Where-Object { $_.Actions[0].Execute -eq ''' + Exe + ''' } | Unregister-ScheduledTask -Confirm:$false"',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then
    RemoveSchedules;
  if (Step = usPostUninstall) and DirExists(ExpandConstant('{localappdata}\Skiff')) then
    if SuppressibleMsgBox('Also delete your macros and browsing data? This cannot be undone.', mbConfirmation,
      MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES then
      DelTree(ExpandConstant('{localappdata}\Skiff'), True, True, True);
end;
