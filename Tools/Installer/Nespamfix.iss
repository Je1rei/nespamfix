#define Product "Nespamfix"
#ifndef Payload
  #error Pass /DPayload with the unpacked release directory
#endif
#define Version GetVersionNumbersString(Payload + "\Nespamfix.exe")
#ifndef DisplayVersion
  #define DisplayVersion Version
#endif

[Setup]
AppId={{BA6428BC-099A-4C8B-BB5D-B03A9E184D99}
AppName={#Product}
AppVersion={#DisplayVersion}
AppPublisher=je1rei
AppPublisherURL=https://github.com/Je1rei/nespamfix
DefaultDirName={autopf}\Nespamfix
DisableDirPage=yes
UsePreviousAppDir=no
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\Nespamfix.exe
OutputBaseFilename=Nespamfix-{#DisplayVersion}-Setup-win-x64
SetupIconFile=..\..\Assets\icon.ico
WizardStyle=modern
SolidCompression=yes
CloseApplications=no

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Files]
Source: "{#Payload}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs; Excludes: "*.pdb"
Source: "Migration.ps1"; DestDir: "{app}"; Flags: ignoreversion
Source: "Migration.ps1"; Flags: dontcopy

[Icons]
Name: "{commonprograms}\Nespamfix"; Filename: "{app}\Nespamfix.exe"; WorkingDir: "{app}"

[Run]
Filename: "{app}\Nespamfix.exe"; WorkingDir: "{app}"; Description: "Запустить Nespamfix"; Flags: postinstall nowait skipifsilent runascurrentuser; Check: CanLaunch

[UninstallRun]
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File ""{app}\Migration.ps1"" -Mode Remove -InstallDir ""{app}"""; Flags: runhidden waituntilterminated; RunOnceId: "NespamfixAutostart"

[Code]
var
  MigrationPage: TInputQueryWizardPage;
  PortableChoice: TInputOptionWizardPage;
  HasInstallation, PortableDetected: Boolean;
  MigrationOk: Boolean;
  NetFixPage: TInputOptionWizardPage;
  NetFixFound: Integer;
  ImportItem, StopItem, ServiceItem: Integer;

procedure DetectNetFix;
var
  Status: Integer;
begin
  NetFixFound := 0;
  if not DirExists(ExpandConstant('{pf64}\dotnet\shared\Microsoft.WindowsDesktop.App')) then exit;
  ExtractTemporaryFile('Nespamfix.exe');
  ExtractTemporaryFile('Nespamfix.dll');
  ExtractTemporaryFile('Nespamfix.runtimeconfig.json');
  ExtractTemporaryFile('Nespamfix.deps.json');
  ExtractTemporaryFile('DiscordRPC.dll');
  ExtractTemporaryFile('Newtonsoft.Json.dll');
  if not Exec(ExpandConstant('{tmp}\Nespamfix.exe'), '--netfix-check', ExpandConstant('{tmp}'),
    SW_HIDE, ewWaitUntilTerminated, Status) or (Status < 0) or (Status > 7) then
  begin
    Log('NetFix check failed. The application will check again at startup.');
    exit;
  end;
  NetFixFound := Status;
  Log(Format('NetFix detection = %d', [Status]));
  if Status = 0 then exit;
  NetFixPage := CreateInputOptionPage(MigrationPage.ID, 'Переход с NetFix и Zapret',
    'Выберите действия после установки',
    'Без отметок всё останется как есть. Существующие настройки и результаты Nespamfix сохранятся. ' +
    'При остановке программ или удалении службы соединение через них прервётся.',
    False, False);
  if (Status and 1) <> 0 then
    ImportItem := NetFixPage.Add('Перенести настройки интерфейса и результаты тестов совместимых стратегий NetFix');
  if (Status and 2) <> 0 then
    StopItem := NetFixPage.Add('Завершить NetFix и внешний Zapret, выключить автозапуск NetFix и его Zapret');
  if (Status and 4) <> 0 then
    ServiceItem := NetFixPage.Add('Остановить и удалить службу «zapret» из Windows. Файлы останутся на диске');
end;

function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  if (NetFixFound and 4) = 0 then exit;
  if (CurPageID = NetFixPage.ID) and NetFixPage.Values[ServiceItem] then
    Result := MsgBox('Остановить и удалить службу «zapret»? Для повторного запуска службы её придётся зарегистрировать заново.',
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES;
end;

procedure ApplyNetFixChoices;
var
  Flags, Status: Integer;
begin
  if NetFixFound = 0 then exit;
  Flags := 0;
  if ((NetFixFound and 1) <> 0) and NetFixPage.Values[ImportItem] then Flags := Flags + 1;
  if ((NetFixFound and 2) <> 0) and NetFixPage.Values[StopItem] then Flags := Flags + 2;
  if ((NetFixFound and 4) <> 0) and NetFixPage.Values[ServiceItem] then Flags := Flags + 4;
  if Flags = 0 then exit;
  if not Exec(ExpandConstant('{app}\Nespamfix.exe'), '--netfix-transition ' + IntToStr(Flags),
      ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, Status) or (Status <> 0) then
    SuppressibleMsgBox('Не все действия с NetFix выполнены. Подробности в журнале Nespamfix. ' +
      'При запуске программа снова проверит конфликты.', mbError, MB_OK, IDOK);
end;

function RunMigration(const ScriptDir, Mode, Destination, OldDir: String): Integer;
var
  Arguments: String;
begin
  Arguments := '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' +
    AddBackslash(ScriptDir) + 'Migration.ps1" -Mode ' + Mode +
    ' -InstallDir "' + Destination + '"';
  if OldDir <> '' then
    Arguments := Arguments + ' -OldDir "' + RemoveBackslashUnlessRoot(OldDir) + '"';
  if not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    Arguments, ScriptDir, SW_HIDE, ewWaitUntilTerminated, Result) then
    Result := -1;
  Log(Format('Nespamfix migration %s returned %d', [Mode, Result]));
end;

procedure SelectPortableFolder(Sender: TObject);
var
  Folder: String;
begin
  Folder := MigrationPage.Values[0];
  if BrowseForFolder('Папка с прежним Nespamfix.exe', Folder, False) then
    MigrationPage.Values[0] := Folder;
end;

function IsLocalPreview(const Version: String): Boolean; forward;

function UsePortableFolder: Boolean;
begin
  Result := False;
  if HasInstallation then exit;
  Result := PortableDetected or PortableChoice.Values[0];
end;

function PortableFolder: String;
begin
  Result := '';
  if UsePortableFolder then Result := Trim(MigrationPage.Values[0]);
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := False;
  if PageID = MigrationPage.ID then
    Result := not UsePortableFolder
  else if not HasInstallation then
    if PageID = PortableChoice.ID then Result := PortableDetected;
end;

function CreateInstallationPage(const Destination: String): Integer;
var
  Existing, Target: Int64;
  FileName, Heading, Details: String;
  Info: TOutputMsgWizardPage;
begin
  FileName := AddBackslash(Destination) + 'Nespamfix.exe';
  HasInstallation := FileExists(FileName);
  if HasInstallation then
  begin
    Heading := 'Найдена установленная копия Nespamfix';
    Details := 'Установщик заменит файлы программы версией {#DisplayVersion}.';
    if GetPackedVersion(FileName, Existing) and StrToVersion('{#Version}', Target) then
    begin
      Heading := 'Установлена версия Nespamfix ' + VersionToStr(Existing);
      if ComparePackedVersion(Existing, Target) = 0 then
        Details := 'Установщик заменит файлы программы версией {#DisplayVersion}.'
      else if (ComparePackedVersion(Existing, Target) > 0) and not IsLocalPreview(VersionToStr(Existing)) then
        Details := 'Установленная версия новее. Для обновления скачайте более новый установщик.'
      else
        Details := 'Nespamfix обновится до версии {#DisplayVersion}.';
    end;
    Info := CreateOutputMsgPage(wpSelectDir, 'Обновление Nespamfix', Heading,
      Details + #13#10#13#10 + 'Настройки, стратегии и результаты сканирования сохранятся.' + #13#10#13#10 + 'Папка программы' + #13#10 + Destination);
    Result := Info.ID;
  end
  else
  begin
    PortableChoice := CreateInputOptionPage(wpSelectDir, 'Установка Nespamfix',
      'Перенос данных из портативной версии',
      'Если вы впервые устанавливаете Nespamfix, нажмите «Далее». ' +
      'Настройки из профиля Windows загрузятся автоматически.', False, False);
    PortableChoice.Add('Я запускал Nespamfix из архива и хочу выбрать его папку');
    Result := PortableChoice.ID;
  end;
end;

procedure InitializeWizard;
var
  Detection: AnsiString;
  BrowseButton: TNewButton;
  AfterID: Integer;
begin
  ExtractTemporaryFile('Migration.ps1');
  AfterID := CreateInstallationPage(WizardDirValue);
  MigrationPage := CreateInputQueryPage(AfterID, 'Переход с портативной версии',
    'Сохранение настроек и результатов сканирования',
    'Выберите папку с прежним Nespamfix.exe. Если данные уже есть в профиле Windows, ' +
    'установщик их не заменит. Чтобы пропустить перенос, оставьте поле пустым.');
  MigrationPage.Add('Папка портативной версии Nespamfix', False);
  BrowseButton := TNewButton.Create(MigrationPage);
  BrowseButton.Parent := MigrationPage.Surface;
  BrowseButton.Caption := 'Обзор…';
  BrowseButton.Width := ScaleX(80);
  BrowseButton.Left := MigrationPage.SurfaceWidth - BrowseButton.Width;
  BrowseButton.Top := MigrationPage.Edits[0].Top;
  MigrationPage.Edits[0].Width := BrowseButton.Left - ScaleX(8);
  BrowseButton.OnClick := @SelectPortableFolder;
  if not HasInstallation then
    if (RunMigration(ExpandConstant('{tmp}'), 'Detect', WizardDirValue, '') = 0)
       and LoadStringFromFile(ExpandConstant('{tmp}\legacy-path.txt'), Detection) then
    begin
      MigrationPage.Values[0] := Trim(UTF8Decode(Detection));
      PortableDetected := MigrationPage.Values[0] <> '';
    end;
  DetectNetFix;
end;

function IsLocalPreview(const Version: String): Boolean;
var
  FileName, Digest: String;
begin
  Result := False;
  if (Version <> '1.2.2.1') and (Version <> '1.2.2.2') then exit;
  FileName := AddBackslash(WizardDirValue) + 'Nespamfix.dll';
  if not FileExists(FileName) then exit;
  Digest := Uppercase(GetSHA256OfFile(FileName));
  Result := ((Version = '1.2.2.1') and (Digest = '673FD85959B64D93BEF4C27A7F3392E63CC4C0FE6AD2AF80C5A12DDADA766733')) or
            ((Version = '1.2.2.2') and (Digest = '9A9133F8D58FD45A602294B07616F6BA0EE86C63E72E91C377BAD4E65B6FEC6A'));
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Status: Integer;
  ExistingVersion, SetupVersion: Int64;
begin
  Result := '';
  if GetPackedVersion(AddBackslash(WizardDirValue) + 'Nespamfix.exe', ExistingVersion)
     and StrToVersion('{#Version}', SetupVersion)
     and (ComparePackedVersion(ExistingVersion, SetupVersion) > 0)
     and not IsLocalPreview(VersionToStr(ExistingVersion)) then
  begin
    Result := 'Уже установлена более новая версия Nespamfix (' + VersionToStr(ExistingVersion) + ').';
    exit;
  end;
  if Pos(Chr(34), PortableFolder) > 0 then
  begin
    Result := 'Укажите путь к папке без кавычек.';
    exit;
  end;
  Status := RunMigration(ExpandConstant('{tmp}'), 'Check', WizardDirValue, PortableFolder);
  case Status of
    0: Result := '';
    10: Result := 'Закройте Nespamfix через меню значка рядом с часами и повторите установку.';
    11: Result := 'В указанной папке не найден Nespamfix.exe. Выберите папку старой копии или очистите поле.';
    12: Result := 'Для Nespamfix нужен Microsoft .NET Desktop Runtime 8 или новее (x64). ' +
      'Скачайте его с https://dotnet.microsoft.com/download/dotnet/8.0 и повторите установку.';
    13: Result := 'Задача автозапуска Nespamfix принадлежит другой учётной записи или содержит другие команды. ' +
      'Войдите под владельцем задачи и повторите установку.';
    14: Result := 'Запустите установщик из той же учётной записи Windows, в которой пользовались Nespamfix.';
  else
    Result := 'Не удалось проверить перенос данных Nespamfix. Код ' + IntToStr(Status) + '.';
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    MigrationOk := RunMigration(ExpandConstant('{app}'), 'Apply',
      ExpandConstant('{app}'), PortableFolder) = 0;
    if not MigrationOk then
      RaiseException('Не удалось завершить перенос автозапуска. Повторите установку перед запуском Nespamfix.');
    ApplyNetFixChoices;
  end;
end;

function CanLaunch: Boolean;
begin
  Result := MigrationOk;
end;
