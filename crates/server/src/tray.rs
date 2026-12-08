//! Ícone na bandeja do sistema (System Tray) para o servidor da loja.
//!
//! Mantém o servidor HTTP rodando em segundo plano sem abrir janela de console,
//! exibindo o status atual e permitindo parar/iniciar, reiniciar e realizar backup.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use gestao_comercial_server::{create_offline_backup, RunningServer, ServerConfig};
use rfd::{MessageButtons, MessageDialog, MessageLevel};
use tokio::sync::mpsc;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::WindowId;

const APP_TITLE: &str = "Servidor Gestão Comercial";

#[derive(Debug, Clone)]
enum ServerStatus {
    Starting,
    Running(std::net::SocketAddr),
    Restarting,
    Stopping,
    Stopped,
    Error,
}

#[derive(Debug)]
enum ServerCommand {
    Start,
    Stop,
    Restart,
    Backup,
    ShutdownAndExit,
}

#[derive(Debug)]
enum TrayUserEvent {
    Menu(MenuEvent),
    StatusChanged(ServerStatus),
    BackupStarted,
    BackupFinished(Result<PathBuf, String>),
    ExitReady,
}

/// Executa o servidor com ícone na bandeja do sistema.
pub fn run_with_tray(config: ServerConfig) -> anyhow::Result<()> {
    // Impede duas instâncias simultâneas do servidor na mesma pasta de dados.
    let Some(_instance_lock) = acquire_single_instance_lock(&config) else {
        tracing::warn!("outra instância de gestao_servidor já está em execução");
        let _ = MessageDialog::new()
            .set_level(MessageLevel::Info)
            .set_title(APP_TITLE)
            .set_description(
                "O Servidor Gestão Comercial já está em execução.\n\nVerifique o ícone na bandeja do sistema (próximo ao relógio).",
            )
            .set_buttons(MessageButtons::Ok)
            .show();
        return Ok(());
    };

    let event_loop = EventLoop::<TrayUserEvent>::with_user_event()
        .build()
        .context("falha ao criar loop de eventos da bandeja do sistema")?;
    event_loop.set_control_flow(ControlFlow::Wait);

    let proxy = event_loop.create_proxy();

    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = menu_proxy.send_event(TrayUserEvent::Menu(event));
    })));

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("falha ao iniciar runtime assíncrono do servidor")?;

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    runtime.spawn(server_supervisor(config.clone(), cmd_rx, proxy));

    let mut app = TrayApp::new(config, cmd_tx);
    event_loop
        .run_app(&mut app)
        .context("falha no loop da bandeja do sistema")?;

    // Garante encerramento limpo das tarefas assíncronas antes de sair.
    runtime.shutdown_timeout(std::time::Duration::from_secs(3));
    Ok(())
}

/// Tarefa assíncrona que gerencia o ciclo de vida do servidor HTTP.
async fn server_supervisor(
    config: ServerConfig,
    mut cmd_rx: mpsc::UnboundedReceiver<ServerCommand>,
    proxy: EventLoopProxy<TrayUserEvent>,
) {
    let mut running: Option<RunningServer> = None;

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            ServerCommand::Start => {
                if running.is_some() {
                    continue;
                }
                let _ = proxy.send_event(TrayUserEvent::StatusChanged(ServerStatus::Starting));
                match RunningServer::start(config.clone()).await {
                    Ok(server) => {
                        let addr = server.bind_addr();
                        running = Some(server);
                        let _ = proxy.send_event(TrayUserEvent::StatusChanged(
                            ServerStatus::Running(addr),
                        ));
                    }
                    Err(err) => {
                        let msg = format!("{err:#}");
                        tracing::error!(error = %msg, "falha ao iniciar servidor");
                        let _ = proxy.send_event(TrayUserEvent::StatusChanged(ServerStatus::Error));
                        show_dialog_async(
                            MessageLevel::Error,
                            APP_TITLE,
                            format!(
                                "Não foi possível iniciar o servidor em {}.\n\nDetalhes: {}",
                                config.bind_addr, msg
                            ),
                        );
                    }
                }
            }
            ServerCommand::Stop => {
                if let Some(server) = running.take() {
                    let _ = proxy.send_event(TrayUserEvent::StatusChanged(ServerStatus::Stopping));
                    if let Err(err) = server.stop().await {
                        tracing::error!(error = %format!("{err:#}"), "erro ao parar servidor");
                    }
                }
                let _ = proxy.send_event(TrayUserEvent::StatusChanged(ServerStatus::Stopped));
            }
            ServerCommand::Restart => {
                let _ = proxy.send_event(TrayUserEvent::StatusChanged(ServerStatus::Restarting));
                if let Some(server) = running.take() {
                    if let Err(err) = server.stop().await {
                        tracing::error!(
                            error = %format!("{err:#}"),
                            "erro ao parar servidor durante reinicialização"
                        );
                    }
                }
                match RunningServer::start(config.clone()).await {
                    Ok(server) => {
                        let addr = server.bind_addr();
                        running = Some(server);
                        let _ = proxy.send_event(TrayUserEvent::StatusChanged(
                            ServerStatus::Running(addr),
                        ));
                    }
                    Err(err) => {
                        let msg = format!("{err:#}");
                        tracing::error!(error = %msg, "falha ao reiniciar servidor");
                        let _ = proxy.send_event(TrayUserEvent::StatusChanged(ServerStatus::Error));
                        show_dialog_async(
                            MessageLevel::Error,
                            APP_TITLE,
                            format!(
                                "Não foi possível reiniciar o servidor em {}.\n\nDetalhes: {}",
                                config.bind_addr, msg
                            ),
                        );
                    }
                }
            }
            ServerCommand::Backup => {
                let _ = proxy.send_event(TrayUserEvent::BackupStarted);
                let result = match &running {
                    Some(server) => server.create_backup().await,
                    None => create_offline_backup(&config).await,
                };
                match result {
                    Ok(path) => {
                        tracing::info!(arquivo = %path.display(), "backup manual realizado pela bandeja do sistema");
                        let _ = proxy.send_event(TrayUserEvent::BackupFinished(Ok(path)));
                    }
                    Err(err) => {
                        let msg = format!("{err:#}");
                        tracing::error!(error = %msg, "falha ao realizar backup pela bandeja do sistema");
                        let _ = proxy.send_event(TrayUserEvent::BackupFinished(Err(msg)));
                    }
                }
            }
            ServerCommand::ShutdownAndExit => {
                if let Some(server) = running.take() {
                    let _ = proxy.send_event(TrayUserEvent::StatusChanged(ServerStatus::Stopping));
                    if let Err(err) = server.stop().await {
                        tracing::error!(
                            error = %format!("{err:#}"),
                            "erro ao parar servidor no encerramento"
                        );
                    }
                }
                let _ = proxy.send_event(TrayUserEvent::ExitReady);
                break;
            }
        }
    }
}

struct TrayMenuItems {
    status_item: MenuItem,
    backup_item: MenuItem,
    toggle_item: MenuItem,
    restart_item: MenuItem,
    open_backups_item: MenuItem,
    exit_item: MenuItem,
    backup_id: MenuId,
    toggle_id: MenuId,
    restart_id: MenuId,
    open_backups_id: MenuId,
    exit_id: MenuId,
}

struct TrayApp {
    config: ServerConfig,
    cmd_tx: mpsc::UnboundedSender<ServerCommand>,
    tray_icon: Option<TrayIcon>,
    items: Option<TrayMenuItems>,
    status: ServerStatus,
    backup_in_progress: bool,
    exiting: bool,
}

impl TrayApp {
    fn new(config: ServerConfig, cmd_tx: mpsc::UnboundedSender<ServerCommand>) -> Self {
        Self {
            config,
            cmd_tx,
            tray_icon: None,
            items: None,
            status: ServerStatus::Starting,
            backup_in_progress: false,
            exiting: false,
        }
    }

    fn init_tray(&mut self) -> anyhow::Result<()> {
        let status_item = MenuItem::new("Iniciando servidor...", false, None);
        let backup_item = MenuItem::new("Realizar backup", true, None);
        let toggle_item = MenuItem::new("Parar servidor", false, None);
        let restart_item = MenuItem::new("Reiniciar servidor", false, None);
        let open_backups_item = MenuItem::new("Abrir pasta de backups", true, None);
        let exit_item = MenuItem::new("Sair", true, None);

        let backup_id = backup_item.id().clone();
        let toggle_id = toggle_item.id().clone();
        let restart_id = restart_item.id().clone();
        let open_backups_id = open_backups_item.id().clone();
        let exit_id = exit_item.id().clone();

        let menu = Menu::new();
        menu.append(&status_item)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&backup_item)?;
        menu.append(&toggle_item)?;
        menu.append(&restart_item)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&open_backups_item)?;
        menu.append(&exit_item)?;

        let icon = load_tray_icon();
        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Gestão Comercial — Iniciando servidor...")
            .with_icon(icon)
            .build()
            .context("falha ao criar ícone na bandeja do sistema")?;

        self.tray_icon = Some(tray_icon);
        self.items = Some(TrayMenuItems {
            status_item,
            backup_item,
            toggle_item,
            restart_item,
            open_backups_item,
            exit_item,
            backup_id,
            toggle_id,
            restart_id,
            open_backups_id,
            exit_id,
        });
        self.refresh_ui();
        Ok(())
    }

    fn refresh_ui(&self) {
        let Some(items) = &self.items else {
            return;
        };

        let is_busy = matches!(
            self.status,
            ServerStatus::Starting | ServerStatus::Restarting | ServerStatus::Stopping
        ) || self.exiting;

        let (status_label, tooltip, toggle_label) = match &self.status {
            ServerStatus::Starting => (
                "Iniciando servidor...".to_owned(),
                "Gestão Comercial — Iniciando servidor...".to_owned(),
                "Parar servidor",
            ),
            ServerStatus::Running(addr) => (
                format!("● Servidor ativo (porta {})", addr.port()),
                format!("Gestão Comercial — Servidor ativo ({addr})"),
                "Parar servidor",
            ),
            ServerStatus::Restarting => (
                "Reiniciando servidor...".to_owned(),
                "Gestão Comercial — Reiniciando servidor...".to_owned(),
                "Parar servidor",
            ),
            ServerStatus::Stopping => (
                "Parando servidor...".to_owned(),
                "Gestão Comercial — Parando servidor...".to_owned(),
                "Iniciar servidor",
            ),
            ServerStatus::Stopped => (
                "○ Servidor parado".to_owned(),
                "Gestão Comercial — Servidor parado".to_owned(),
                "Iniciar servidor",
            ),
            ServerStatus::Error => (
                "✕ Erro ao iniciar servidor".to_owned(),
                "Gestão Comercial — Erro ao iniciar servidor".to_owned(),
                "Iniciar servidor",
            ),
        };

        items.status_item.set_text(&status_label);
        items.toggle_item.set_text(toggle_label);
        items.toggle_item.set_enabled(!is_busy && !self.backup_in_progress);
        items.restart_item.set_enabled(!is_busy && !self.backup_in_progress);
        items.backup_item.set_text(if self.backup_in_progress {
            "Realizando backup..."
        } else {
            "Realizar backup"
        });
        items.backup_item.set_enabled(!is_busy && !self.backup_in_progress);
        items.open_backups_item.set_enabled(!self.exiting);
        items.exit_item.set_enabled(!self.exiting);

        if let Some(tray) = &self.tray_icon {
            let _ = tray.set_tooltip(Some(tooltip));
        }
    }

    fn handle_menu_event(&mut self, event: MenuEvent) {
        let Some(items) = &self.items else {
            return;
        };

        if event.id == items.backup_id {
            if !self.backup_in_progress && !self.exiting {
                let _ = self.cmd_tx.send(ServerCommand::Backup);
            }
        } else if event.id == items.toggle_id {
            if self.exiting {
                return;
            }
            match self.status {
                ServerStatus::Running(_) => {
                    let _ = self.cmd_tx.send(ServerCommand::Stop);
                }
                ServerStatus::Stopped | ServerStatus::Error => {
                    let _ = self.cmd_tx.send(ServerCommand::Start);
                }
                _ => {}
            }
        } else if event.id == items.restart_id {
            if !self.exiting {
                let _ = self.cmd_tx.send(ServerCommand::Restart);
            }
        } else if event.id == items.open_backups_id {
            open_folder_in_explorer(&self.config.backup_dir);
        } else if event.id == items.exit_id && !self.exiting {
            self.exiting = true;
            self.refresh_ui();
            let _ = self.cmd_tx.send(ServerCommand::ShutdownAndExit);
        }
    }
}

impl ApplicationHandler<TrayUserEvent> for TrayApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.tray_icon.is_none() {
            if let Err(err) = self.init_tray() {
                tracing::error!(error = %format!("{err:#}"), "falha ao inicializar bandeja do sistema");
                event_loop.exit();
                return;
            }
            let _ = self.cmd_tx.send(ServerCommand::Start);
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        _event: WindowEvent,
    ) {
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: TrayUserEvent) {
        match event {
            TrayUserEvent::Menu(menu_event) => self.handle_menu_event(menu_event),
            TrayUserEvent::StatusChanged(status) => {
                self.status = status;
                self.refresh_ui();
            }
            TrayUserEvent::BackupStarted => {
                self.backup_in_progress = true;
                self.refresh_ui();
            }
            TrayUserEvent::BackupFinished(result) => {
                self.backup_in_progress = false;
                self.refresh_ui();
                match result {
                    Ok(path) => {
                        let file_name = path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string());
                        let folder = path
                            .parent()
                            .map(|parent| parent.display().to_string())
                            .unwrap_or_default();
                        show_dialog_async(
                            MessageLevel::Info,
                            APP_TITLE,
                            format!(
                                "Backup realizado com sucesso!\n\nArquivo: {file_name}\nPasta: {folder}"
                            ),
                        );
                    }
                    Err(err) => {
                        show_dialog_async(
                            MessageLevel::Error,
                            APP_TITLE,
                            format!("Não foi possível realizar o backup.\n\nDetalhes: {err}"),
                        );
                    }
                }
            }
            TrayUserEvent::ExitReady => {
                // Remove o ícone da bandeja imediatamente antes de encerrar o loop.
                self.tray_icon = None;
                self.items = None;
                event_loop.exit();
            }
        }
    }
}

/// Carrega o ícone da bandeja a partir do recurso embutido no executável Windows,
/// com fallback para `icon.ico` ao lado do executável ou um ícone padrão em memória.
fn load_tray_icon() -> Icon {
    #[cfg(target_os = "windows")]
    {
        if let Ok(icon) = Icon::from_resource(1, None) {
            return icon;
        }
        if let Ok(exe_path) = std::env::current_exe() {
            if let Some(dir) = exe_path.parent() {
                let candidate = dir.join("icon.ico");
                if candidate.exists() {
                    if let Ok(icon) = Icon::from_path(&candidate, None) {
                        return icon;
                    }
                }
            }
        }
    }

    // Fallback garantido: ícone 16x16 verde-azulado sólido caso o recurso não esteja disponível.
    let width = 16u32;
    let height = 16u32;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        rgba.extend_from_slice(&[24, 144, 96, 255]);
    }
    Icon::from_rgba(rgba, width, height).expect("ícone fallback RGBA inválido")
}

/// Exibe uma caixa de mensagem nativa sem bloquear o loop da bandeja.
fn show_dialog_async(level: MessageLevel, title: &'static str, message: String) {
    let message = Arc::new(message);
    std::thread::spawn(move || {
        let _ = MessageDialog::new()
            .set_level(level)
            .set_title(title)
            .set_description(message.as_str())
            .set_buttons(MessageButtons::Ok)
            .show();
    });
}

/// Abre a pasta de backups no gerenciador de arquivos do sistema.
fn open_folder_in_explorer(dir: &PathBuf) {
    if let Err(err) = std::fs::create_dir_all(dir) {
        tracing::error!(error = %err, pasta = %dir.display(), "falha ao criar pasta de backups");
        return;
    }

    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(dir).spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

/// Adquire lock exclusivo em arquivo para impedir múltiplas instâncias simultâneas do servidor.
/// O sistema operacional libera o lock automaticamente quando o processo encerra (mesmo em falha).
fn acquire_single_instance_lock(config: &ServerConfig) -> Option<std::fs::File> {
    let lock_dir = config
        .database_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let _ = std::fs::create_dir_all(lock_dir);
    let lock_path = lock_dir.join("gestao_servidor.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)
        .ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(err)) => {
            tracing::warn!(error = %err, path = %lock_path.display(), "não foi possível adquirir lock de instância única");
            Some(file)
        }
    }
}
