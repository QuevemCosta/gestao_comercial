//! Descoberta do endereço do servidor da loja para o cliente Slint.
//!
//! Prioridade:
//! 1. Variável de ambiente `GESTAO_SERVER_URL` (ex.: `http://192.168.0.10:8080`).
//! 2. Arquivo `terminal.conf` ao lado do executável (`server_url=http://...`).
//! 3. `None`: executa em modo local autônomo (compatibilidade com instalações individuais).

use std::fs;
use std::path::PathBuf;

pub fn configured_server_url() -> Option<String> {
    if let Ok(env_url) = std::env::var("GESTAO_SERVER_URL") {
        let trimmed = env_url.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }

    let conf_path = terminal_conf_path()?;
    let raw = fs::read_to_string(conf_path).ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some(value) = trimmed.strip_prefix("server_url=") {
            let url = value.trim();
            if !url.is_empty() {
                return Some(url.to_owned());
            }
        }
    }
    None
}

fn terminal_conf_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("terminal.conf"))
}
