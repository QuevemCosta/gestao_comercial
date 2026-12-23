//! Camada de apresentação (Slint).
//!
//! `format` converte valores digitados e exibidos, `controller` traduz ações da tela em
//! casos de uso e `app` liga os componentes da janela aos controladores.
//! Nenhuma regra de negócio ou SQL vive nesta camada.

pub mod app;
pub mod controller;
pub mod format;
pub mod login;
pub mod receipt;
pub mod rental_term;

slint::include_modules!();

pub use app::{run, run_with_session};
pub use login::{run_login, AuthenticatedSession};