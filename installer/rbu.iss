#if VER < EncodeVer(6,3,0)
  #error Inno Setup 6.3 or newer is required to compile this script.
#endif

; RBU - Rust Bulk Uninstaller
; Build with scripts/build-installer.ps1, or pass the defines to ISCC directly.

#ifndef AppVersion
  #define AppVersion "0.6.3"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
#ifndef SourceDir
  #define SourceDir "..\target\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif
#ifndef OutputBaseFilename
  #define OutputBaseFilename "rbu-setup"
#endif

[Setup]
AppId={{461164CA-041C-427C-909C-8F6706A55383}
AppName=RBU - Rust Bulk Uninstaller (winters27)
UninstallDisplayName=RBU - Rust Bulk Uninstaller (winters27)
AppVersion={#AppVersion}
AppPublisher=winters27 and RBU contributors
AppPublisherURL=https://github.com/winters27/RBU-Rust-Bulk-Uninstaller
AppSupportURL=https://github.com/winters27/RBU-Rust-Bulk-Uninstaller
AppUpdatesURL=https://github.com/winters27/RBU-Rust-Bulk-Uninstaller
DefaultDirName={autopf}\RBU (winters27)
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}
SetupIconFile=..\assets\rbu.ico
UninstallDisplayIcon={app}\rbu-gui.exe
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes
ChangesEnvironment=yes
CloseApplications=yes

#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif

[Files]
Source: "{#SourceDir}\rbu-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\rbu.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion

[Tasks]
Name: "startmenuicon"; Description: "Create a &Start Menu shortcut"; GroupDescription: "Shortcuts:"
Name: "desktopicon"; Description: "Create a &Desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked
Name: "addtopath"; Description: "Add the rbu CLI to &PATH"; GroupDescription: "Command line:"; Flags: unchecked

[Icons]
Name: "{autoprograms}\RBU - Rust Bulk Uninstaller (winters27)"; Filename: "{app}\rbu-gui.exe"; Tasks: startmenuicon
Name: "{autodesktop}\RBU - Rust Bulk Uninstaller (winters27)"; Filename: "{app}\rbu-gui.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\rbu-gui.exe"; Description: "Launch RBU"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: dirifempty; Name: "{app}"

[Code]
const
  EnvironmentKeyHKCU = 'Environment';
  EnvironmentKeyHKLM = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  SignatureCacheFile = 'sig-cache.v1';
  UpdateTempPrefix = 'rbu-update-';
  ReparsePointAttribute = $400;

function NormalizePathEntry(const Entry: String): String;
var
  Value: String;
begin
  Value := Trim(Entry);
  if Length(Value) >= 2 then
    if (Value[1] = '"') and (Value[Length(Value)] = '"') then
      Value := Copy(Value, 2, Length(Value) - 2);
  Result := RemoveBackslashUnlessRoot(Value);
end;

function SamePathEntry(const A, B: String): Boolean;
begin
  Result := CompareText(NormalizePathEntry(A), NormalizePathEntry(B)) = 0;
end;

function PathContains(const Value, Entry: String): Boolean;
var
  Rest, Item: String;
  Separator: Integer;
begin
  Result := False;
  Rest := Value;
  while True do
  begin
    Separator := Pos(';', Rest);
    if Separator > 0 then
    begin
      Item := Copy(Rest, 1, Separator - 1);
      Delete(Rest, 1, Separator);
    end
    else
    begin
      Item := Rest;
      Rest := '';
    end;

    if SamePathEntry(Item, Entry) then
    begin
      Result := True;
      Exit;
    end;

    if Separator = 0 then
      Break;
  end;
end;

function AddPathEntry(const Value, Entry: String): String;
begin
  if PathContains(Value, Entry) then
    Result := Value
  else if Value = '' then
    Result := Entry
  else if Value[Length(Value)] = ';' then
    Result := Value + Entry
  else
    Result := Value + ';' + Entry;
end;

function RemovePathEntry(const Value, Entry: String): String;
var
  Rest, Item: String;
  Separator: Integer;
begin
  Rest := Value;
  Result := '';
  while True do
  begin
    Separator := Pos(';', Rest);
    if Separator > 0 then
    begin
      Item := Copy(Rest, 1, Separator - 1);
      Delete(Rest, 1, Separator);
    end
    else
    begin
      Item := Rest;
      Rest := '';
    end;

    if (Item <> '') and (not SamePathEntry(Item, Entry)) then
    begin
      if Result <> '' then
        Result := Result + ';';
      Result := Result + Item;
    end;

    if Separator = 0 then
      Break;
  end;
end;

procedure UpdatePath(const RootKey: Integer; const SubKey: String; const Entry: String; const Add: Boolean);
var
  Value, NewValue: String;
begin
  if not RegQueryStringValue(RootKey, SubKey, 'Path', Value) then
    Value := '';

  if Add then
    NewValue := AddPathEntry(Value, Entry)
  else
    NewValue := RemovePathEntry(Value, Entry);

  if NewValue = Value then
    Exit;

  if NewValue = '' then
  begin
    if RootKey = HKCU then
      RegDeleteValue(HKCU, SubKey, 'Path')
    else if not RegWriteExpandStringValue(HKLM, SubKey, 'Path', '') then
      Log('Could not clear PATH under ' + SubKey);
    Exit;
  end;

  if not RegWriteExpandStringValue(RootKey, SubKey, 'Path', NewValue) then
    Log('Could not update PATH under ' + SubKey);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Entry: String;
begin
  if CurStep <> ssPostInstall then
    Exit;

  Entry := ExpandConstant('{app}');
  if WizardIsTaskSelected('addtopath') then
  begin
    if IsAdminInstallMode then
    begin
      UpdatePath(HKLM, EnvironmentKeyHKLM, Entry, True);
      UpdatePath(HKCU, EnvironmentKeyHKCU, Entry, False);
    end
    else
    begin
      UpdatePath(HKCU, EnvironmentKeyHKCU, Entry, True);
    end;
  end
  else
  begin
    if IsAdminInstallMode then
    begin
      UpdatePath(HKLM, EnvironmentKeyHKLM, Entry, False);
      UpdatePath(HKCU, EnvironmentKeyHKCU, Entry, False);
    end
    else
      UpdatePath(HKCU, EnvironmentKeyHKCU, Entry, False);
  end;
end;

function RbuLocalRoot: String;
begin
  Result := AddBackslash(ExpandConstant('{localappdata}')) + 'rbu';
end;

function RbuRoamingRoot: String;
begin
  Result := AddBackslash(ExpandConstant('{userappdata}')) + 'rbu';
end;

function IsReparsePoint(const Path: String): Boolean;
var
  FindRec: TFindRec;
begin
  Result := False;
  if not FindFirst(Path, FindRec) then
    Exit;
  try
    Result := (FindRec.Attributes and ReparsePointAttribute) <> 0;
  finally
    FindClose(FindRec);
  end;
end;

function SafeDeleteTree(const Path: String): Boolean;
var
  FindRec: TFindRec;
  EntryName, EntryPath: String;
  IsDirectory, IsReparse: Boolean;
begin
  Result := True;
  if not FindFirst(AddBackslash(Path) + '*', FindRec) then
  begin
    if DirExists(Path) then
      Result := RemoveDir(Path);
    Exit;
  end;
  try
    repeat
      EntryName := FindRec.Name;
      if (EntryName <> '.') and (EntryName <> '..') then
      begin
        EntryPath := AddBackslash(Path) + EntryName;
        IsDirectory := (FindRec.Attributes and FILE_ATTRIBUTE_DIRECTORY) <> 0;
        IsReparse := (FindRec.Attributes and ReparsePointAttribute) <> 0;
        if IsReparse then
        begin
          // Never descend through a symlink or junction. Removing the link
          // itself is safe and leaves its target untouched.
          if IsDirectory then
          begin
            if not RemoveDir(EntryPath) then
              Result := False;
          end
          else if not DeleteFile(EntryPath) then
            Result := False;
        end
        else if IsDirectory then
        begin
          if not SafeDeleteTree(EntryPath) then
            Result := False;
        end
        else if not DeleteFile(EntryPath) then
          Result := False;
      end;
    until not FindNext(FindRec);
  finally
    FindClose(FindRec);
  end;
  if DirExists(Path) and (not RemoveDir(Path)) then
    Result := False;
end;

procedure RemoveOwnedTree(const Path: String);
begin
  if not DirExists(Path) then
    Exit;
  if IsReparsePoint(Path) then
  begin
    Log('Refusing to traverse reparse point: ' + Path);
    Exit;
  end;
  if not SafeDeleteTree(Path) then
    Log('Could not remove all entries under: ' + Path);
end;

procedure RemoveEmptyOwnedDir(const Path: String);
begin
  if DirExists(Path) and (not IsReparsePoint(Path)) then
    RemoveDir(Path);
end;

procedure RemoveOwnedTempEntries(const Root: String);
var
  FindRec: TFindRec;
  EntryName, EntryPath: String;
begin
  if Root = '' then
    Exit;
  if not FindFirst(AddBackslash(Root) + UpdateTempPrefix + '*', FindRec) then
    Exit;
  try
    repeat
      EntryName := FindRec.Name;
      if (Length(EntryName) > Length(UpdateTempPrefix)) and
         (CompareText(Copy(EntryName, 1, Length(UpdateTempPrefix)), UpdateTempPrefix) = 0) then
      begin
        EntryPath := AddBackslash(Root) + EntryName;
        if (FindRec.Attributes and ReparsePointAttribute) <> 0 then
        begin
          if (FindRec.Attributes and FILE_ATTRIBUTE_DIRECTORY) <> 0 then
          begin
            if not RemoveDir(EntryPath) then
              Log('Could not remove updater reparse entry: ' + EntryPath);
          end
          else if not DeleteFile(EntryPath) then
            Log('Could not remove updater reparse entry: ' + EntryPath);
        end
        else if (FindRec.Attributes and FILE_ATTRIBUTE_DIRECTORY) <> 0 then
          RemoveOwnedTree(EntryPath)
        else
          DeleteFile(EntryPath);
      end;
    until not FindNext(FindRec);
  finally
    FindClose(FindRec);
  end;
end;

procedure CleanupLegacyTempUpdaters;
var
  EnvTemp, LocalTemp: String;
begin
  EnvTemp := GetEnv('TMP');
  if EnvTemp = '' then
    EnvTemp := GetEnv('TEMP');
  LocalTemp := AddBackslash(ExpandConstant('{localappdata}')) + 'Temp';
  if EnvTemp = '' then
    EnvTemp := LocalTemp;
  RemoveOwnedTempEntries(EnvTemp);
  if CompareText(EnvTemp, LocalTemp) <> 0 then
    RemoveOwnedTempEntries(LocalTemp);
end;

procedure CleanupRuntimeLeftovers;
var
  LocalRoot, RoamingRoot: String;
begin
  LocalRoot := RbuLocalRoot;
  RoamingRoot := RbuRoamingRoot;
  if IsReparsePoint(LocalRoot) then
    Log('Refusing to clean a reparse-point Local AppData root: ' + LocalRoot)
  else
  begin
    RemoveOwnedTree(LocalRoot + '\staging');
    DeleteFile(LocalRoot + '\' + SignatureCacheFile);
  end;
  if IsReparsePoint(RoamingRoot) then
    Log('Refusing to clean a reparse-point Roaming AppData root: ' + RoamingRoot)
  else
  begin
    DeleteFile(RoamingRoot + '\gui-state.json.tmp');
    DeleteFile(RoamingRoot + '\uninstall-history.json.tmp');
  end;
end;

function HasPurgeDataSwitch: Boolean;
var
  Index: Integer;
begin
  Result := CompareText(ExpandConstant('{param:PURGEDATA|0}'), '1') = 0;
  if Result then
    Exit;
  for Index := 1 to ParamCount do
    if CompareText(ParamStr(Index), '/PURGEDATA') = 0 then
    begin
      Result := True;
      Exit;
    end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Entry, LocalRoot, RoamingRoot: String;
  PurgeData: Boolean;
begin
  if CurUninstallStep <> usUninstall then
    Exit;

  Entry := ExpandConstant('{app}');
  if IsAdminInstallMode then
    UpdatePath(HKLM, EnvironmentKeyHKLM, Entry, False)
  else
    UpdatePath(HKCU, EnvironmentKeyHKCU, Entry, False);

  CleanupLegacyTempUpdaters;

  LocalRoot := RbuLocalRoot;
  RoamingRoot := RbuRoamingRoot;
  PurgeData := HasPurgeDataSwitch;
  if (not PurgeData) and (not UninstallSilent) then
  begin
    if MsgBox(
      'Also remove saved data shared with other RBU builds?' + #13#10#13#10 +
      'This removes configuration, notes, tags, hidden and protected lists, ' +
      'uninstall history, logs, and .reg backups.' + #13#10#13#10 +
      'Choose No to keep this data for a future reinstall.',
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      PurgeData := True;
  end;

  if PurgeData then
  begin
    RemoveOwnedTree(RoamingRoot);
    RemoveOwnedTree(LocalRoot);
  end
  else
  begin
    CleanupRuntimeLeftovers;
    RemoveEmptyOwnedDir(RoamingRoot);
    RemoveEmptyOwnedDir(LocalRoot);
  end;
end;
