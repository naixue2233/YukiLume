#ifndef AppVer
  #error Build with scripts\package.ps1
#endif
#define ProjectURL "https://github.com/naixue2233/YukiLume"

[Setup]
AppId={{84CB6EF7-B0BA-43D7-AA29-EBC1E9AF4281}
AppName=YukiLume
AppVersion={#AppVer}
AppPublisher=naixue2233
AppPublisherURL={#ProjectURL}
AppUpdatesURL={#ProjectURL}/releases
VersionInfoVersion={#NumericVer}
VersionInfoProductVersion={#NumericVer}
VersionInfoProductTextVersion={#AppVer}
DefaultDirName={localappdata}\Programs\YukiLume
DefaultGroupName=YukiLume
DisableProgramGroupPage=yes
AllowNoIcons=yes
PrivilegesRequired=lowest
MinVersion=10.0
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile={#AppIcon}
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=YukiLume-{#AppVer}-setup-x64
WizardStyle=modern
Compression=lzma2
SolidCompression=yes
UninstallDisplayIcon={app}\YukiLume.exe
CloseApplications=no
RestartApplications=no
UsePreviousAppDir=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
#if FileExists(CompilerPath + "Languages\ChineseSimplified.isl")
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "..\dist\YukiLume.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\docs\updates-and-installer.md"; DestDir: "{app}\docs"; Flags: ignoreversion

[Icons]
Name: "{group}\YukiLume"; Filename: "{app}\YukiLume.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\YukiLume"; Filename: "{app}\YukiLume.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\YukiLume.exe"; Description: "{cm:LaunchProgram,YukiLume}"; Flags: postinstall unchecked nowait skipifsilent

[Code]
function InUse: Boolean;
var F: TFileStream;
    Exe: String;
begin
  Result := False;
  Exe := ExpandConstant('{app}\YukiLume.exe');
  if FileExists(Exe) then
    try
      F := TFileStream.Create(Exe, fmOpenReadWrite or fmShareExclusive);
      F.Free;
    except
      Result := True;
    end;
end;

function CloseHint: String;
begin
  if ActiveLanguage = 'chinesesimplified' then
    Result := '无法替换文件。请从托盘退出 YukiLume，检查文件权限后重试。'
  else
    Result := 'Exit YukiLume from the system tray and check file permissions before retrying.';
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var OldVersion, NewVersion: Int64;
begin
  Result := '';
  if InUse then
    Result := CloseHint
  else if GetPackedVersion(ExpandConstant('{app}\YukiLume.exe'), OldVersion) and
          StrToVersion('{#NumericVer}', NewVersion) and
          (ComparePackedVersion(OldVersion, NewVersion) > 0) then
    Result := 'A newer version of YukiLume is already installed.';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var Code: Integer;
    Hint: String;
begin
  if CurStep = ssPostInstall then
    if not Exec(ExpandConstant('{app}\YukiLume.exe'), '--migrate-startup',
                ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
    begin
      if ActiveLanguage = 'chinesesimplified' then
        Hint := '安装已完成。请在「设置 → 启动与后台」检查原有的开机启动项。'
      else
        Hint := 'Installation finished. Check the previous login entry in Startup settings.';
      Log(Hint);
      SuppressibleMsgBox(Hint, mbInformation, MB_OK, IDOK);
    end;
end;

function InitializeUninstall: Boolean;
begin
  Result := not InUse;
  if not Result then SuppressibleMsgBox(CloseHint, mbError, MB_OK, IDOK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var Cmd, Exe, Key: String;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    Key := 'Software\Microsoft\Windows\CurrentVersion\Run';
    Exe := '"' + ExpandConstant('{app}\YukiLume.exe') + '"';
    if RegQueryStringValue(HKCU, Key, 'RAM Atlas', Cmd) and
       ((CompareText(Trim(Cmd), Exe + ' --hidden') = 0) or
        (CompareText(Trim(Cmd), Exe + ' --login') = 0)) then
      RegDeleteValue(HKCU, Key, 'RAM Atlas');
  end;
end;
