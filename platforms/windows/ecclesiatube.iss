; Ecclesia Tube: Inno Setup 6 Optional Windows Installer Script
; Matches MSI UpgradeCode/AppId ({9B4D7E21-5C83-4F16-A2D4-7E91C3B85A10}) so live OS-wide v4
; icon synchronization updates shortcuts and Add/Remove Programs DisplayIcon cleanly.

#define AppName "Ecclesia Tube"
#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef NumericVersion
  #define NumericVersion "0.1.0.0"
#endif
#ifndef ReleaseDate
  #define ReleaseDate "2026-12-23"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
#ifndef OutDir
  #define OutDir "..\..\dist"
#endif
#ifndef BinDir
  #define BinDir "..\..\target\release"
#endif
#ifndef OutputBase
  #define OutputBase "EcclesiaTube-v" + AppVersion + "-" + ReleaseDate + "-win-" + Arch + "-setup"
#endif
#define AppPublisher "EccleSoft Labs"
#define AppURL "https://github.com/abelokoj/EcclesiaTube"
#define AppExeName "ecclesiatube.exe"
#define CliExeName "ecclesiatube-cli.exe"
#define AppUserModelId "com.ecclesiasoft.ecclesiatube"

[Setup]
AppId={{9B4D7E21-5C83-4F16-A2D4-7E91C3B85A10}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} v{#AppVersion} ({#ReleaseDate})
VersionInfoVersion={#NumericVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}/issues
AppUpdatesURL={#AppURL}/releases
DefaultDirName={autopf}\Ecclesia Tube
DefaultGroupName={#AppName}
AllowNoIcons=yes
OutputDir={#OutDir}
OutputBaseFilename={#OutputBase}
SetupIconFile=ecclesiatube.ico
UninstallDisplayIcon={app}\{#AppExeName}
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#elif Arch == "x86"
; 32-bit build runs natively on 32-bit Windows 10 and via WOW64 on 64-bit x64/ARM64 Windows
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ChangesEnvironment=yes
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
; Windows 10 1703 (Creators Update, build 15063) through Windows 11 / Server 2019-2025
MinVersion=10.0.15063
CloseApplications=force

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "registerprotocol"; Description: "Register ecclesiatube:// deep-link protocol handler"; GroupDescription: "System Integration:"
Name: "addtopath"; Description: "Add ecclesiatube-cli to user PATH (requires new terminal)"; GroupDescription: "System Integration:"; Flags: unchecked

[Files]
Source: "{#BinDir}\ecclesiatube.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\ecclesiatube-cli.exe"; DestDir: "{app}\bin"; DestName: "{#CliExeName}"; Flags: ignoreversion
#ifdef CrtDir
Source: "{#CrtDir}\msvcp140.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#CrtDir}\vcruntime140.dll"; DestDir: "{app}"; Flags: ignoreversion
#if Arch != "x86"
Source: "{#CrtDir}\vcruntime140_1.dll"; DestDir: "{app}"; Flags: ignoreversion
#endif
#endif
Source: "ecclesiatube.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "app_icons\app-icon-*.ico"; DestDir: "{app}\app_icons"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; AppUserModelID: "{#AppUserModelId}"
Name: "{group}\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"; IconFilename: "{app}\{#AppExeName}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\{#AppExeName}"; AppUserModelID: "{#AppUserModelId}"; Tasks: desktopicon

[Registry]
; App Paths and Applications metadata
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\{#AppExeName}"; ValueType: string; ValueName: ""; ValueData: "{app}\{#AppExeName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Microsoft\Windows\CurrentVersion\App Paths\{#AppExeName}"; ValueType: string; ValueName: "Path"; ValueData: "{app}"
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}"; ValueType: string; ValueName: "AppUserModelID"; ValueData: "{#AppUserModelId}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"
Root: HKA; Subkey: "Software\Classes\Applications\{#AppExeName}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"",0"

; ecclesiatube:// URL protocol registration
Root: HKA; Subkey: "Software\Classes\ecclesiatube"; ValueType: string; ValueName: ""; ValueData: "URL:Ecclesia Tube Protocol"; Tasks: registerprotocol; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\ecclesiatube"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""; Tasks: registerprotocol
Root: HKA; Subkey: "Software\Classes\ecclesiatube"; ValueType: string; ValueName: "AppUserModelID"; ValueData: "{#AppUserModelId}"; Tasks: registerprotocol
Root: HKA; Subkey: "Software\Classes\ecclesiatube\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"",0"; Tasks: registerprotocol
Root: HKA; Subkey: "Software\Classes\ecclesiatube\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" ""%1"""; Tasks: registerprotocol

; Append {app}\bin to user PATH when selected
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{code:GetPathWithAppBin}"; Tasks: addtopath; Check: NeedsAddPath(ExpandConstant('{app}\bin'))

[Code]
function NormalizePathEntry(const PathEntry: string): string;
begin
  Result := Trim(PathEntry);
  while (Length(Result) > 1) and (Result[Length(Result)] = '\') do
    Delete(Result, Length(Result), 1);
end;

function NeedsAddPath(Param: string): boolean;
var
  OrigPath: string;
  Target: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', OrigPath) then
  begin
    Result := True;
    exit;
  end;
  if Trim(OrigPath) = '' then
  begin
    Result := True;
    exit;
  end;
  Target := Uppercase(NormalizePathEntry(Param));
  Result := Pos(';' + Target + ';', ';' + Uppercase(OrigPath) + ';') = 0;
end;

function GetPathWithAppBin(Param: string): string;
var
  OrigPath: string;
  BinDir: string;
begin
  BinDir := ExpandConstant('{app}\bin');
  if (not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', OrigPath)) or (Trim(OrigPath) = '') then
  begin
    Result := BinDir;
  end
  else if OrigPath[Length(OrigPath)] = ';' then
  begin
    Result := OrigPath + BinDir;
  end
  else
  begin
    Result := OrigPath + ';' + BinDir;
  end;
end;

procedure RemoveDirFromUserPath(const DirToRemove: string);
var
  OrigPath, NewPath, Entry, Target: string;
  SepPos: Integer;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', OrigPath) then
    exit;

  Target := Uppercase(NormalizePathEntry(DirToRemove));
  NewPath := '';

  while Length(OrigPath) > 0 do
  begin
    SepPos := Pos(';', OrigPath);
    if SepPos > 0 then
    begin
      Entry := Copy(OrigPath, 1, SepPos - 1);
      Delete(OrigPath, 1, SepPos);
    end
    else
    begin
      Entry := OrigPath;
      OrigPath := '';
    end;

    if (Trim(Entry) <> '') and (Uppercase(NormalizePathEntry(Entry)) <> Target) then
    begin
      if NewPath <> '' then
        NewPath := NewPath + ';';
      NewPath := NewPath + Entry;
    end;
  end;

  RegWriteExpandStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', NewPath);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
  begin
    RemoveDirFromUserPath(ExpandConstant('{app}\bin'));
  end;
end;

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
