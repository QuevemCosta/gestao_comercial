//! Tela de login e conexão ao servidor (`gestao_servidor`) no modo multi-usuário.
//! Executa a autenticação em thread `tokio` sem travar a interface Slint.

use std::sync::{Arc, Mutex, OnceLock};

use gestao_comercial_protocol::LoginResponse;
use slint::ComponentHandle;

use crate::api_client::ApiClient;

use super::LoginWindow;

/// Resultado bem-sucedido da tela de login em modo multi-usuário.
#[derive(Clone)]
pub struct AuthenticatedSession {
    pub client: ApiClient,
    pub login: LoginResponse,
}

/// Exibe a janela de login Slint e retorna a sessão autenticada (ou `None` se o usuário fechar).
pub fn run_login(default_server_url: &str) -> Result<Option<AuthenticatedSession>, slint::PlatformError> {
    let ui = LoginWindow::new()?;
    ui.set_server_url(default_server_url.into());

    let result: Arc<Mutex<Option<AuthenticatedSession>>> = Arc::new(Mutex::new(None));
    let weak = ui.as_weak();
    let result_slot = Arc::clone(&result);

    ui.on_submit_login(move || {
        let Some(ui) = weak.upgrade() else { return };
        let url = ui.get_server_url().to_string();
        let username = ui.get_username().to_string();
        let password = ui.get_password().to_string();

        if url.trim().is_empty() || username.trim().is_empty() || password.is_empty() {
            ui.set_error_message("Informe endereço do servidor, usuário e senha.".into());
            return;
        }

        ui.set_busy(true);
        ui.set_error_message("".into());

        let weak_cb = ui.as_weak();
        let slot_cb = Arc::clone(&result_slot);
        let host_label = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "terminal".to_owned());

        let rt = login_runtime();
        match rt {
            Ok(rt) => {
                rt.spawn(async move {
                    let outcome = async move {
                        let mut client = ApiClient::new(url)?;
                        let login = client.login(&username, &password, &host_label).await?;
                        Ok::<_, crate::api_client::ApiClientError>(AuthenticatedSession {
                            client,
                            login,
                        })
                    }
                    .await;

                    let _ = slint::invoke_from_event_loop(move || {
                        let Some(ui) = weak_cb.upgrade() else { return };
                        ui.set_busy(false);
                        match outcome {
                            Ok(session) => {
                                if let Ok(mut guard) = slot_cb.lock() {
                                    *guard = Some(session);
                                }
                                let _ = ui.hide();
                            }
                            Err(err) => {
                                ui.set_error_message(err.to_string().into());
                            }
                        }
                    });
                });
            }
            Err(err) => {
                ui.set_busy(false);
                ui.set_error_message(err.into());
            }
        }
    });

    ui.run()?;
    let session = result.lock().ok().and_then(|mut guard| guard.take());
    Ok(session)
}

fn login_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    match RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|err| err.to_string())
    }) {
        Ok(rt) => Ok(rt),
        Err(err) => Err(err.clone()),
    }
}
