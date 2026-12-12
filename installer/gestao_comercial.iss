; Instalador da Gestão Comercial (Modos: PC Principal Servidor+Terminal, Terminal Adicional e Local).
; Gere os executáveis antes: cargo build --release --workspace

#define MyAppName "Gestão Comercial"
#define MyAppVersion "1.0.0"
#define MyAppPublisher "Quevem Costa"
#define MyAppExe "gestao_comercial.exe"
#define MyServerExe "gestao_servidor.exe"

[Setup]
; Mantenha o mesmo AppId em todas as versões para que a atualização substitua a anterior.
AppId={{8F3C2B1E-6D4A-4B7E-9C21-5A0F7E3D9B42}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
; Pasta na raiz do disco C, fora de Program Files: os dados precisam ser gravados pelos usuários.
DefaultDirName=C:\GestaoComercial
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
OutputDir=..\dist
OutputBaseFilename=GestaoComercial-Setup-{#MyAppVersion}
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#MyAppExe}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; Instalação para todos os usuários, com privilégio de administrador,
; necessária para criar a pasta na raiz do C:, abrir porta no Firewall e definir permissões.
PrivilegesRequired=admin
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Types]
Name: "server"; Description: "PC Principal (Servidor da Loja + Terminal)"
Name: "terminal"; Description: "Terminal Adicional (Conecta ao Servidor na Rede Local)"
Name: "standalone"; Description: "Computador Único (Modo Local sem Servidor)"

[Components]
Name: "client"; Description: "Aplicativo Gestão Comercial (Terminal)"; Types: server terminal standalone; Flags: fixed
Name: "server"; Description: "Servidor Multi-Usuário da Loja (porta 8080)"; Types: server

[Tasks]
Name: "desktopicon"; Description: "Criar atalho na área de trabalho"; Flags: unchecked
Name: "firewall"; Description: "Liberar porta 8080 no Firewall do Windows (Rede Privada)"; Components: server
Name: "serverautostart"; Description: "Iniciar o servidor automaticamente com o Windows"; Components: server

[Dirs]
; Pasta de dados: usada pelo servidor (ou modo local) para banco SQLite WAL, logs e backups.
Name: "{app}\Dados"; Permissions: users-modify

[Files]
Source: "redist\vc_redist.x64.exe"; DestDir: "{tmp}"; Flags: deleteafterinstall; Check: NeedsVCRedist
Source: "..\target\release\{#MyAppExe}"; DestDir: "{app}"; Flags: ignoreversion; Components: client
Source: "..\target\release\{#MyServerExe}"; DestDir: "{app}"; Flags: ignoreversion; Components: server
Source: "..\assets\icon.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; IconFilename: "{app}\icon.ico"
Name: "{group}\Servidor {#MyAppName}"; Filename: "{app}\{#MyServerExe}"; IconFilename: "{app}\icon.ico"; Components: server
Name: "{group}\Desinstalar {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; IconFilename: "{app}\icon.ico"; Tasks: desktopicon
Name: "{commonstartup}\Servidor {#MyAppName}"; Filename: "{app}\{#MyServerExe}"; IconFilename: "{app}\icon.ico"; Tasks: serverautostart

[Run]
Filename: "{tmp}\vc_redist.x64.exe"; Parameters: "/install /quiet /norestart"; StatusMsg: "Instalando dependências do Windows (Visual C++ Runtime)..."; Flags: waituntilterminated; Check: NeedsVCRedist
Filename: "netsh"; Parameters: "advfirewall firewall add rule name=""Gestao Comercial Servidor"" dir=in action=allow protocol=TCP localport=8080 profile=private"; Flags: runhidden; Tasks: firewall
Filename: "{app}\{#MyServerExe}"; Description: "Iniciar Servidor da Loja"; Flags: nowait postinstall skipifsilent; Components: server
Filename: "{app}\{#MyAppExe}"; Description: "Abrir {#MyAppName}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "netsh"; Parameters: "advfirewall firewall delete rule name=""Gestao Comercial Servidor"""; Flags: runhidden; RunOnceId: "RemoveFirewallRule"

[Code]
var
  ServerUrlPage: TInputQueryWizardPage;

function NeedsVCRedist: Boolean;
var
  Installed: Cardinal;
begin
  Result := True;
  if RegQueryDWordValue(HKLM, 'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\X64', 'Installed', Installed) then
  begin
    if (Installed = 1) and FileExists(ExpandConstant('{sys}\vcruntime140.dll')) then
      Result := False;
  end;
end;

procedure InitializeWizard;
begin
  ServerUrlPage := CreateInputQueryPage(
    wpSelectComponents,
    'Conexão com o Servidor da Loja',
    'Informe o endereço do PC Principal na rede local.',
    'Exemplo: http://192.168.0.10:8080. O terminal usará este endereço para login e sincronização.'
  );
  ServerUrlPage.Add('Endereço do servidor:', False);
  ServerUrlPage.Values[0] := 'http://192.168.0.10:8080';
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := False;
  if PageID = ServerUrlPage.ID then
    Result := (WizardSetupType(False) <> 'terminal');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ConfPath: String;
  TargetUrl: String;
begin
  if CurStep = ssPostInstall then
  begin
    ConfPath := ExpandConstant('{app}\terminal.conf');
    if WizardSetupType(False) = 'server' then
    begin
      SaveStringToFile(ConfPath, '# Configurado automaticamente pelo instalador (PC Principal)' + #13#10 + 'server_url=http://127.0.0.1:8080' + #13#10, False);
    end
    else if WizardSetupType(False) = 'terminal' then
    begin
      TargetUrl := Trim(ServerUrlPage.Values[0]);
      if TargetUrl <> '' then
        SaveStringToFile(ConfPath, '# Configurado automaticamente pelo instalador (Terminal)' + #13#10 + 'server_url=' + TargetUrl + #13#10, False);
    end
    else
    begin
      if FileExists(ConfPath) then
        DeleteFile(ConfPath);
    end;
  end;
end;

// A pasta {app}\Dados não é removida na desinstalação, porque contém o banco e os backups.
