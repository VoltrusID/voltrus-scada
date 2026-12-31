; Voltrus SCADA for one Windows PC (a local station): the operator console
; (voltrus-native.exe) and the server (voltrus.exe), which runs as the
; VoltrusSCADA Windows service bound to 127.0.0.1, so closing the console never
; stops polling, alarms, history or writes. The plant data (config.yaml,
; data.db, logs, and station.toml, the console's sign-in) lives in
; %ProgramData%\Voltrus SCADA and survives upgrades and, unless asked,
; uninstalls.
;
; Built by native/scripts/installer-windows.ps1 (Inno Setup 6.3 or later):
;   ISCC /DAppVersion=x.y.z /DAppNumericVersion=x.y.z.0 /DBinDir=<target\release>
;        /DOutputDir=<dist> /DOutputBaseFilename=<name> voltrus-scada.iss
; The installer is not code-signed: SmartScreen warns before it runs.
;
; Silent use: setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART [/LOG=<file>]
;             unins000.exe /VERYSILENT /SUPPRESSMSGBOXES [/REMOVEDATA]
; Setup exits with code 10 when the station could not be set up (the files are
; installed; the reason is in Setup's log). The station commands' output goes
; to a file in Setup's private temporary folder, and is appended to
; <station dir>\logs\setup.log only once `station init` has secured that
; folder: %ProgramData% lets standard users create folders, so Setup writes
; nothing into the station folder before then.

#if Ver < EncodeVer(6, 3, 0)
  #error Inno Setup 6.3 or later is required
#endif
#ifndef AppVersion
  #error Pass the version: ISCC /DAppVersion=x.y.z
#endif
#ifndef AppNumericVersion
  #define AppNumericVersion "0.0.0.0"
#endif
; Paths relative to this script; installer-windows.ps1 passes absolute ones.
#define RepoDir "..\..\.."
#ifndef BinDir
  #define BinDir RepoDir + "\target\release"
#endif
#ifndef OutputDir
  #define OutputDir RepoDir + "\dist"
#endif
#ifndef OutputBaseFilename
  #define OutputBaseFilename "voltrus-scada-windows-x86_64-setup"
#endif

[Setup]
AppId={{95662E10-F305-4B38-AEED-35BE71D9FE12}
AppName=Voltrus SCADA
AppVersion={#AppVersion}
AppVerName=Voltrus SCADA {#AppVersion}
AppPublisher=JoyoDigitama
AppPublisherURL=https://voltrus.id/voltrus-scada
AppSupportURL=https://github.com/VoltrusID/voltrus-scada
AppCopyright=Copyright (c) 2026 JoyoDigitama
VersionInfoVersion={#AppNumericVersion}
VersionInfoProductName=Voltrus SCADA
VersionInfoDescription=Voltrus SCADA Setup
DefaultDirName={autopf}\Voltrus SCADA
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}
SetupIconFile=voltrus.ico
UninstallDisplayIcon={app}\voltrus-native.exe
UninstallDisplayName=Voltrus SCADA
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupLogging=yes
; A running console is closed for the upgrade and not restarted elevated.
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "startatsignin"; Description: "Start the console when anyone signs in to Windows"; GroupDescription: "Console:"; Flags: unchecked

[Files]
Source: "{#BinDir}\voltrus-native.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\voltrus.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoDir}\NOTICE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoDir}\THIRD-PARTY-LICENSES.md"; DestDir: "{app}"; Flags: ignoreversion
; A build that adds licensed code to the Core (the official Enterprise build)
; passes that code's licence: /DExtraLicense=<path>.
#ifdef ExtraLicense
Source: "{#ExtraLicense}"; DestDir: "{app}"; DestName: "LICENSE-Enterprise.txt"; Flags: ignoreversion
#endif
; The console's bundled third-party works, as in the macOS app bundle.
Source: "{#RepoDir}\native\packaging\licenses\OFL-JetBrainsMono.txt"; DestDir: "{app}\Licenses"; Flags: ignoreversion
Source: "{#RepoDir}\native\packaging\licenses\OFL-PlusJakartaSans.txt"; DestDir: "{app}\Licenses"; Flags: ignoreversion
Source: "{#RepoDir}\native\packaging\licenses\LICENSE-lucide.txt"; DestDir: "{app}\Licenses"; Flags: ignoreversion
Source: "{#RepoDir}\native\packaging\licenses\NOTICE-voltrus-tools.md"; DestDir: "{app}\Licenses"; Flags: ignoreversion
Source: "{#RepoDir}\native\packaging\licenses\gpui-LICENSE-APACHE.txt"; DestDir: "{app}\Licenses"; Flags: ignoreversion
Source: "{#RepoDir}\native\packaging\licenses\iTerm2-Color-Schemes-LICENSE.txt"; DestDir: "{app}\Licenses"; Flags: ignoreversion
Source: "{#RepoDir}\native\packaging\licenses\muxy-LICENSE.txt"; DestDir: "{app}\Licenses"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Voltrus SCADA"; Filename: "{app}\voltrus-native.exe"; WorkingDir: "{app}"; Comment: "Voltrus SCADA operator console"
Name: "{autodesktop}\Voltrus SCADA"; Filename: "{app}\voltrus-native.exe"; WorkingDir: "{app}"; Comment: "Voltrus SCADA operator console"; Tasks: desktopicon
Name: "{autostartup}\Voltrus SCADA"; Filename: "{app}\voltrus-native.exe"; WorkingDir: "{app}"; Comment: "Voltrus SCADA operator console"; Tasks: startatsignin

; The Voltrus Connect sign-in redirect (Studio's Pro features): Windows starts
; the console with the URL, which hands it to the console waiting for it.
[Registry]
Root: HKA; Subkey: "Software\Classes\voltrus-voltrus-scada"; ValueType: string; ValueName: ""; ValueData: "URL:Voltrus SCADA Studio"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\voltrus-voltrus-scada"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKA; Subkey: "Software\Classes\voltrus-voltrus-scada\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\voltrus-native.exe"" ""%1"""

[Run]
Filename: "{app}\voltrus-native.exe"; Description: "{cm:LaunchProgram,Voltrus SCADA}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[Code]
const
  StationFailedExitCode = 10;
  { Lines of logs\setup.log copied into Setup's own log on a failure. }
  StationLogTail = 40;

var
  StationFailed: Boolean;
  RemovePlantData: Boolean;
  { Where the station commands' output goes: Setup's private temporary
    folder while installing, logs\setup.log in the secured station folder
    when uninstalling. }
  CommandLog: String;
  { The service was running before Setup stopped it for the upgrade. }
  ServiceWasStopped: Boolean;
  { The station was set up and its service started by this run. }
  StationStarted: Boolean;

function StationDir: String;
begin
  Result := ExpandConstant('{commonappdata}\Voltrus SCADA');
end;

function StationLog: String;
begin
  Result := StationDir + '\logs\setup.log';
end;

function InitializeSetup: Boolean;
begin
  CommandLog := ExpandConstant('{tmp}\station-setup.log');
  Result := True;
end;

function InitializeUninstall: Boolean;
begin
  CommandLog := StationLog;
  Result := True;
end;

{ Runs Exe with Params hidden and waits, appending its output to CommandLog.
  True when it exited with 0. }
function RunLogged(const Exe, Params: String): Boolean;
var
  Code: Integer;
  Line: String;
begin
  Line := AddQuotes(Exe) + ' ' + Params;
  SaveStringToFile(CommandLog, '> ' + Line + #13#10, True);
  Log('Running ' + Line);
  { cmd strips the outer quotes and keeps the quoted paths inside. }
  if not Exec(ExpandConstant('{cmd}'), '/C "' + Line + ' >> ' + AddQuotes(CommandLog) + ' 2>&1"',
    ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, Code) then
  begin
    Log(Format('Could not run %s: %s', [Exe, SysErrorMessage(Code)]));
    Result := False;
    Exit;
  end;
  Log(Format('Exit code %d', [Code]));
  Result := Code = 0;
end;

function RunVoltrus(const Exe, Command: String): Boolean;
begin
  Result := RunLogged(Exe, Command + ' --dir ' + AddQuotes(StationDir));
end;

{ Windows' service manager, asked directly: the voltrus.exe on the disk may not
  start (see PrepareToInstall). }
type
  TServiceStatus = record
    ServiceType, CurrentState, ControlsAccepted, Win32ExitCode,
    ServiceSpecificExitCode, CheckPoint, WaitHint: DWORD;
  end;

const
  ServiceName = 'VoltrusSCADA';
  SC_MANAGER_CONNECT = $0001;
  SERVICE_QUERY_STATUS = $0004;
  SERVICE_STOP = $0020;
  SERVICE_CONTROL_STOP = 1;
  SERVICE_STOPPED = 1;
  SERVICE_START_PENDING = 2;
  SERVICE_STOP_PENDING = 3;
  ServicePollMs = 250;
  { Per wait, as `voltrus service stop` does. }
  ServiceWaitMs = 60000;

function OpenSCManager(MachineName, DatabaseName: String; Access: DWORD): UINT_PTR;
  external 'OpenSCManagerW@advapi32.dll stdcall';
function OpenService(Manager: UINT_PTR; Name: String; Access: DWORD): UINT_PTR;
  external 'OpenServiceW@advapi32.dll stdcall';
function QueryServiceStatus(Service: UINT_PTR; var Status: TServiceStatus): BOOL;
  external 'QueryServiceStatus@advapi32.dll stdcall';
function ControlService(Service: UINT_PTR; Control: DWORD; var Status: TServiceStatus): BOOL;
  external 'ControlService@advapi32.dll stdcall';
function CloseServiceHandle(Handle: UINT_PTR): BOOL;
  external 'CloseServiceHandle@advapi32.dll stdcall';

{ The service's state once it is neither starting nor stopping, or the state
  it is stuck in after ServiceWaitMs. 0 when Windows does not say. }
function SettledState(Service: UINT_PTR): DWORD;
var
  Status: TServiceStatus;
  Waited: Integer;
begin
  Result := 0;
  Waited := 0;
  while QueryServiceStatus(Service, Status) do
  begin
    Result := Status.CurrentState;
    if ((Result <> SERVICE_START_PENDING) and (Result <> SERVICE_STOP_PENDING)) or
      (Waited >= ServiceWaitMs) then
      Exit;
    Sleep(ServicePollMs);
    Waited := Waited + ServicePollMs;
  end;
  Result := 0;
end;

{ Stops the service and waits for it. True when it ran and is stopped now;
  False when there is no service, it was stopped already or it does not stop. }
function StopRunningService: Boolean;
var
  Manager, Service: UINT_PTR;
  Status: TServiceStatus;
  State: DWORD;
begin
  Result := False;
  Manager := OpenSCManager('', 'ServicesActive', SC_MANAGER_CONNECT);
  if Manager = 0 then
  begin
    Log('Could not open the service manager: ' + SysErrorMessage(DLLGetLastError));
    Exit;
  end;
  try
    Service := OpenService(Manager, ServiceName, SERVICE_QUERY_STATUS or SERVICE_STOP);
    if Service = 0 then
    begin
      Log('No ' + ServiceName + ' service to stop: ' + SysErrorMessage(DLLGetLastError));
      Exit;
    end;
    try
      if SettledState(Service) = SERVICE_STOPPED then
      begin
        Log('The ' + ServiceName + ' service is stopped already');
        Exit;
      end;
      if not ControlService(Service, SERVICE_CONTROL_STOP, Status) then
        Log('Could not stop the service: ' + SysErrorMessage(DLLGetLastError));
      State := SettledState(Service);
      Result := State = SERVICE_STOPPED;
      if Result then
        Log('Stopped the ' + ServiceName + ' service')
      else
        Log(Format('The %s service did not stop (state %d)', [ServiceName, State]));
    finally
      CloseServiceHandle(Service);
    end;
  finally
    CloseServiceHandle(Manager);
  end;
end;

{ An upgrade replaces voltrus.exe, which the running service holds open. Setup
  must not run the installed voltrus.exe for this: one from before v0.74.5 does
  not start on a PC without the Visual C++ runtime, and Windows then shows
  "VCRUNTIME140.dll was not found" and waits for a click, which an unattended
  install never gets. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  ServiceWasStopped := StopRunningService;
end;

{ Appends the commands' output to logs\setup.log in the station folder, once
  `station init` has secured it. }
procedure KeepCommandLog;
var
  Text: AnsiString;
begin
  if LoadStringFromFile(CommandLog, Text) then
  begin
    ForceDirectories(StationDir + '\logs');
    if not SaveStringToFile(StationLog, Text, True) then
      Log('Could not write ' + StationLog);
  end;
end;

{ A cancelled or failed upgrade leaves the old files in place: start the
  service it stopped again, so the plant is not left unpolled. }
procedure DeinitializeSetup;
var
  Exe: String;
begin
  if not ServiceWasStopped or StationStarted then
    Exit;
  Exe := ExpandConstant('{app}\voltrus.exe');
  if FileExists(Exe) then
    if not RunVoltrus(Exe, 'service start') then
      Log('Could not start the service again after the upgrade stopped');
end;

procedure ReportStationFailure(const Step: String);
var
  Lines: TArrayOfString;
  First, I: Integer;
begin
  StationFailed := True;
  if LoadStringsFromFile(CommandLog, Lines) then
  begin
    First := GetArrayLength(Lines) - StationLogTail;
    if First < 0 then
      First := 0;
    Log('The end of the station commands'' output:');
    for I := First to GetArrayLength(Lines) - 1 do
      Log(Lines[I]);
  end;
  SuppressibleMsgBox('Voltrus SCADA is installed, but this computer could not be set up as a station (' +
    Step + ' failed).' + #13#10#13#10 + 'Details are in Setup''s log, ' + ExpandConstant('{log}') + '.' + #13#10#13#10 +
    'Fix the cause, then use "Set up this computer as a station" in the console, or run Setup again.',
    mbCriticalError, MB_OK, IDOK);
end;

{ After the files: the station (config, database, the console's credential;
  station init also restricts the folder to SYSTEM and Administrators, with
  station.toml readable by Users), then the service, started. }
procedure CurStepChanged(CurStep: TSetupStep);
var
  Exe: String;
begin
  if CurStep <> ssPostInstall then
    Exit;
  Exe := ExpandConstant('{app}\voltrus.exe');
  if not RunVoltrus(Exe, 'station init') then
  begin
    ReportStationFailure('voltrus station init');
    Exit;
  end;
  if not RunVoltrus(Exe, 'service install') then
    ReportStationFailure('voltrus service install')
  else if not RunVoltrus(Exe, 'service start') then
    ReportStationFailure('voltrus service start')
  else
    StationStarted := True;
  KeepCommandLog;
end;

{ The web address `station init` chose (another port when 3000 was taken). }
function StationUrl: String;
var
  Lines: TArrayOfString;
  I: Integer;
begin
  Result := 'http://127.0.0.1:3000';
  if LoadStringsFromFile(StationDir + '\station.toml', Lines) then
    for I := 0 to GetArrayLength(Lines) - 1 do
      if Pos('url = "', Lines[I]) = 1 then
        Result := RemoveQuotes(Copy(Lines[I], 7, Length(Lines[I])));
end;

{ The last page says how to sign in to the web page as admin: the console
  signs in as an operator, who cannot add devices. The password file is gone
  once admin has chosen a password (an upgrade). }
procedure CurPageChanged(CurPageID: Integer);
var
  PasswordFile, Text: String;
begin
  if (CurPageID <> wpFinished) or not StationStarted then
    Exit;
  Text := 'To add devices and screens, open ' + StationUrl + ' in a web browser and sign in as admin.';
  PasswordFile := StationDir + '\initial-admin-password';
  if FileExists(PasswordFile) then
    Text := Text + ' The generated password is in this file; open it with Notepad run as administrator:' + #13#10 +
      PasswordFile;
  WizardForm.FinishedLabel.Caption := WizardForm.FinishedLabel.Caption + #13#10#13#10 + Text;
  WizardForm.IncTopDecHeight(WizardForm.RunList, WizardForm.AdjustLabelHeight(WizardForm.FinishedLabel));
end;

function GetCustomSetupExitCode: Integer;
begin
  if StationFailed then
    Result := StationFailedExitCode
  else
    Result := 0;
end;

function UninstallParam(const Name: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), Name) = 0 then
      Result := True;
end;

{ Before the files go: the service. The plant data stays unless asked for
  (/REMOVEDATA when silent). }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Exe: String;
begin
  case CurUninstallStep of
    usUninstall:
      begin
        Exe := ExpandConstant('{app}\voltrus.exe');
        if FileExists(Exe) then
        begin
          if not RunVoltrus(Exe, 'service stop') then
            Log('voltrus service stop failed; see ' + StationLog);
          if not RunVoltrus(Exe, 'service uninstall') then
            Log('voltrus service uninstall failed; see ' + StationLog);
        end;
        RemovePlantData := UninstallParam('/REMOVEDATA');
        if not RemovePlantData and not UninstallSilent and DirExists(StationDir) then
          RemovePlantData := MsgBox('Also remove the plant data in ' + StationDir + '?' + #13#10#13#10 +
            'This deletes the configuration, the history and alarm database, the users and the logs. ' +
            'Keep them to reinstall or upgrade later.', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES;
      end;
    usPostUninstall:
      if RemovePlantData then
        if not DelTree(StationDir, True, True, True) then
          Log('Could not remove ' + StationDir);
  end;
end;
