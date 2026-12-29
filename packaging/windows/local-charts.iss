; Per-user desktop package. Keep this identity stable across Local Charts upgrades.
; Every payload path is declared explicitly. The build never imports a Windows profile.
#ifndef AppVersion
  #error Use Build-Installer.ps1 to create a neutral package.
#endif
#define Payload "..\..\target\share-payload"
#ifdef Personal
  #define AppBinary "..\..\dist\Local Charts.exe"
#else
  #define AppBinary Payload + "\Local Charts.exe"
#endif

[Setup]
AppId={{23EF9E57-D1D3-4947-AEA9-F69C9653904A}
AppName=Local Charts
AppVersion={#AppVersion}
AppPublisher=Local Charts
AppPublisherURL=https://github.com/sublogik/local-charts
AppUpdatesURL=https://github.com/sublogik/local-charts/releases/latest
#ifdef Development
AppVerName=Local Charts {#AppVersion} (development)
#else
AppVerName=Local Charts {#AppVersion}
#endif
VersionInfoDescription=Local Charts for Windows
VersionInfoProductName=Local Charts
VersionInfoProductTextVersion={#AppVersion}
VersionInfoVersion={#FileVersion}
SetupIconFile=..\..\assets\brand\local-charts.ico
UninstallDisplayIcon={app}\Local Charts.exe
UninstallDisplayName=Local Charts
DefaultDirName={localappdata}\Programs\Local Charts
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
DisableWelcomePage=yes
DisableDirPage=yes
DisableProgramGroupPage=yes
UsePreviousAppDir=no
DisableReadyPage=no
ShowLanguageDialog=no
ChangesAssociations=yes
WizardStyle=modern
Compression=lzma2/normal
; Two threads make byte for byte the same installer as one, a fifth sooner.
CompressionThreads=auto
SolidCompression=yes
CloseApplications=yes
CloseApplicationsFilter=Local Charts.exe
RestartApplications=no
OutputDir=..\..\target\installer-output
#ifdef Personal
OutputBaseFilename=Local-Charts-Personal
#else
  #ifdef Development
OutputBaseFilename=Local-Charts-Development-Setup
  #else
OutputBaseFilename=Local-Charts-Setup
  #endif
#endif

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "zh"; MessagesFile: "ChineseSimplified.isl"
Name: "zh_Hant"; MessagesFile: "ChineseTraditional.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "hi"; MessagesFile: "Hindi.isl"
Name: "pl"; MessagesFile: "compiler:Languages\Polish.isl"

[Files]
Source: "{#AppBinary}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Payload}\Local-Charts-Source.zip"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\WINDOWS.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\docs\stock-data-sources.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\docs\stock-screener.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\docs\chart-paste.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\docs\indicator-templates.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\docs\privacy.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\docs\performance.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\docs\interactive-brokers.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\docs\windows-shortcuts.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\docs\economic-events.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\docs\snapshots.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\..\docs\images\windows-shortcut-remap.png"; DestDir: "{app}\docs\images"; Flags: ignoreversion
Source: "..\..\docs\images\windows-symbol-search.png"; DestDir: "{app}\docs\images"; Flags: ignoreversion
Source: "..\..\docs\images\windows-performance.png"; DestDir: "{app}\docs\images"; Flags: ignoreversion
Source: "..\..\docs\images\windows-calendar.png"; DestDir: "{app}\docs\images"; Flags: ignoreversion
Source: "..\..\docs\images\windows-calendar-filters.png"; DestDir: "{app}\docs\images"; Flags: ignoreversion
Source: "..\..\docs\images\windows-camera.png"; DestDir: "{app}\docs\images"; Flags: ignoreversion
Source: "..\..\assets\fonts\OFL-JetBrainsMono.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\..\assets\fonts\OFL-NotoSansSymbols2.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\..\assets\fonts\OFL-Inter.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\..\assets\fonts\OFL-NotoSansSC.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\..\assets\fonts\OFL-NotoSansDevanagari.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\..\assets\fonts\README.md"; DestDir: "{app}\licenses"; DestName: "FONTS.md"; Flags: ignoreversion
Source: "..\..\crates\market\src\yahoo\NOTICE.md"; DestDir: "{app}\licenses"; DestName: "YAHOO.md"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Local Charts"; Filename: "{app}\Local Charts.exe"; WorkingDir: "{app}"; IconFilename: "{app}\Local Charts.exe"; IconIndex: 0; AppUserModelID: "LocalCharts.Desktop"

[Registry]
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\LocalCharts.Desktop"; ValueType: string; ValueName: "DisplayName"; ValueData: "Local Charts"; Flags: uninsdeletekey
; The app registers its own toast link only when notifications are used.
Root: HKCU; Subkey: "Software\Classes\localcharts-notification"; Flags: dontcreatekey uninsdeletekey

[Run]
Filename: "{app}\Local Charts.exe"; Description: "{cm:LaunchProgram,Local Charts}"; WorkingDir: "{app}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\Local Charts.exe"; WorkingDir: "{app}"; Flags: nowait skipifnotsilent; Check: RestartLocalCharts

[CustomMessages]
en.RemoveProfile=Also permanently delete your Local Charts settings, workspaces, watchlists, drawings, cached data and saved sign-ins for supported data providers on this computer?%n%nChoose No to keep them for a future installation.
de.RemoveProfile=Auch Einstellungen, Arbeitsbereiche, Watchlists, Zeichnungen, Cache und gespeicherte Zugangsdaten für unterstützte Datenanbieter auf diesem Computer dauerhaft löschen?%n%nMit Nein bleiben sie für eine spätere Installation erhalten.
es.RemoveProfile=¿Eliminar también los ajustes, espacios de trabajo, listas, dibujos, caché y credenciales de los proveedores de datos compatibles guardados en este equipo?%n%nElige No para conservarlos para una futura instalación.
zh.RemoveProfile=是否同时永久删除此计算机上的 Local Charts 设置、工作区、自选列表、绘图、缓存以及已保存的受支持数据提供商登录凭据？%n%n选择“否”以保留这些数据供以后安装时使用。
zh_Hant.RemoveProfile=是否一併永久刪除此電腦上的 Local Charts 設定、工作區、自選清單、繪圖、快取及已儲存的支援資料提供者登入資訊？%n%n選擇「否」可保留資料供日後安裝使用。
ru.RemoveProfile=Навсегда удалить также настройки Local Charts, рабочие области, списки, рисунки, кэш и сохранённые на компьютере учётные данные поддерживаемых поставщиков данных?%n%nВыберите «Нет», чтобы сохранить их для повторной установки.
hi.RemoveProfile=क्या इस कंप्यूटर से Local Charts की सेटिंग्स, कार्यक्षेत्र, वॉचलिस्ट, ड्रॉइंग, कैश और समर्थित डेटा प्रदाताओं के सहेजे गए लॉगिन विवरण भी हमेशा के लिए हटाएँ?%n%nअगली बार इंस्टॉल करने के लिए इन्हें रखने हेतु नहीं चुनें।
pl.RemoveProfile=Czy trwale usunąć także ustawienia Local Charts, obszary robocze, listy, rysunki, pamięć podręczną i zapisane na tym komputerze dane logowania do obsługiwanych dostawców danych?%n%nWybierz Nie, aby zachować dane do ponownej instalacji.
en.ProfileKept=Some local data could not be removed. Close Local Charts and check the profile folder and Windows Credential Manager.
de.ProfileKept=Einige lokale Daten konnten nicht entfernt werden. Schließen Sie Local Charts und prüfen Sie den Profilordner und die Windows-Anmeldeinformationsverwaltung.
es.ProfileKept=No se pudieron borrar algunos datos locales. Cierra Local Charts y revisa la carpeta del perfil y el Administrador de credenciales de Windows.
zh.ProfileKept=部分本地数据无法删除。请关闭 Local Charts，检查配置文件夹和 Windows 凭据管理器。
zh_Hant.ProfileKept=無法移除部分本機資料。請關閉 Local Charts 並檢查設定檔資料夾與 Windows 認證管理員。
ru.ProfileKept=Не все данные удалось удалить. Закройте Local Charts и проверьте папку профиля и диспетчер учётных данных Windows.
hi.ProfileKept=कुछ स्थानीय डेटा नहीं हटाया जा सका। Local Charts बंद करें और प्रोफ़ाइल फ़ोल्डर व Windows Credential Manager जाँचें।
pl.ProfileKept=Nie usunięto wszystkich danych. Zamknij Local Charts i sprawdź folder profilu oraz Menedżer poświadczeń systemu Windows.

[Code]
function RestartLocalCharts: Boolean;
begin
  Result := ExpandConstant('{param:LOCALCHARTSRESTART|0}') = '1';
end;

function ProfileAttributes(Name: String): LongWord;
  external 'GetFileAttributesW@kernel32.dll stdcall uninstallonly';
function DeleteSavedItem(Target: String; Kind, Flags: LongWord): BOOL;
  external 'CredDeleteW@advapi32.dll stdcall uninstallonly';

function RemoveKey(const Target: String): Boolean;
begin
  Result := DeleteSavedItem(Target, 1, 0);
  if not Result then Result := DLLGetLastError = 1168;  { not saved }
end;

{ A profile can contain a user-created link. Never recurse through one. }
function PlainTree(const Path: String; Depth: Integer): Boolean;
var
  Entry: TFindRec;
begin
  Result := False;
  if (Depth > 32) or ((ProfileAttributes(Path) and $400) <> 0) then exit;
  if not FindFirst(AddBackslash(Path) + '*', Entry) then exit;
  try
    repeat
      if (Entry.Name <> '.') and (Entry.Name <> '..') then begin
        if (Entry.Attributes and $400) <> 0 then exit;
        if (Entry.Attributes and $10) <> 0 then
          if not PlainTree(AddBackslash(Path) + Entry.Name, Depth + 1) then exit;
      end;
    until not FindNext(Entry);
    Result := True;
  finally
    FindClose(Entry);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Dir: String;
  Complete: Boolean;
begin
  { Setup upgrades and silent uninstalls never enter profile removal. }
  if (CurUninstallStep <> usPostUninstall) or UninstallSilent then exit;
  Dir := ExpandConstant('{localappdata}\Local Charts');
  if not DirExists(Dir) then Dir := ExpandConstant('{localappdata}\IB Charts');
  if (not FileExists(Dir + '\local-charts.sqlite')) and (not FileExists(Dir + '\degenview.sqlite')) then exit;
  if MsgBox(CustomMessage('RemoveProfile'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) <> IDYES then exit;
  Complete := PlainTree(Dir, 0);
  if Complete then Complete := DelTree(Dir, True, True, True);
  if Complete then begin
    if not RemoveKey('LocalCharts.Alpaca/credentials-v1') then Complete := False;
    if not RemoveKey('LocalCharts.Alpaca/sign-in-v1') then Complete := False;
    if not RemoveKey('LocalCharts.Massive/api-key-v1') then Complete := False;
    if not RemoveKey('LocalCharts.Schwab/api-key-v1') then Complete := False;
    if not RemoveKey('LocalCharts.IbkrDesktop/api-key-v1') then Complete := False;
    if not RemoveKey('LocalCharts.Oanda/credentials-v1') then Complete := False;
    if not RemoveKey('LocalCharts.CoinMarketCap/api-key-v1') then Complete := False;
    if not RemoveKey('LocalCharts.Tiingo/api-key-v1') then Complete := False;
    if not RemoveKey('LocalCharts.BitpandaData/api-key-v1') then Complete := False;
    if not RemoveKey('LocalCharts.TwelveData/api-key-v1') then Complete := False;
  end;
  if not Complete then MsgBox(CustomMessage('ProfileKept'), mbInformation, MB_OK);
end;
