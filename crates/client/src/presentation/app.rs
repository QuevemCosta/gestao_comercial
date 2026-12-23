//! Montagem da janela Slint: liga cada componente ao controlador.
//!
//! As guias internas (listagem e formulário) são trocadas aqui, conforme o resultado
//! da ação: a tela só muda de guia quando a operação dá certo, para que o usuário
//! não perca o formulário em caso de erro.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;

use chrono::Datelike;
use gestao_comercial_protocol::{
    CreateUserRequest, Role, SetActiveRequest, UpdateUserRequest, UserDto,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::api_client::{ApiClient, ConnectionState};
use crate::application::reports::ReportTable;
use crate::domain::value_objects::Money;
use crate::infrastructure::config::AppConfig;
use crate::infrastructure::database::Database;
use crate::presentation::login::AuthenticatedSession;

use super::controller::cash_flow::{
    CashAccountForm, CashCategoryForm, CashMovementFilterForm, NewCashMovementForm,
};
use super::controller::logistics::{
    calendar_month_grid, combine_datetime_parts, parse_br_date, shift_month, split_datetime_parts,
    DelivererForm, DeliveryView, DraftLine, NewDeliveryForm, RentalForm, RentalItemForm,
    RentalView,
};
use super::controller::pdv::{PdvCartLine, PdvPaymentLine};
use super::controller::reports::{report_kind_options, report_row};
use super::controller::{
    compose_street, split_street_parts, Controller, CustomerForm, ItemForm, OrderForm, OrderView,
    PaymentView, ProductForm, SaleView, StockAction,
};
use super::{DraftLineRow, MainWindow, PdvCartRow, PdvPaymentRow, UserRow};

/// Abre a janela principal em modo local autônomo.
pub fn run(db: Database, config: AppConfig) -> Result<(), slint::PlatformError> {
    run_with_session(db, config, None)
}

/// Abre a janela principal e executa o laço de eventos até ela ser fechada.
/// Quando `session` é `Some`, ativa a barra de usuário, gerenciamento de usuários (Admin)
/// e atualização automática da tela via SSE.
pub fn run_with_session(
    db: Database,
    config: AppConfig,
    session: Option<AuthenticatedSession>,
) -> Result<(), slint::PlatformError> {
    let ui = MainWindow::new()?;
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    let controller = Rc::new(RefCell::new(Controller::with_config(db, config)));

    ui.set_report_kind_options(model(report_kind_options()));
    refresh_or_report(&ui, &controller);

    wire_navigation(&ui, &controller);
    wire_dashboard(&ui, &controller);
    wire_pdv(&ui, &controller);
    wire_products(&ui, &controller);
    wire_categories(&ui, &controller);
    wire_stock(&ui, &controller);
    wire_customers(&ui, &controller);
    wire_orders(&ui, &controller);
    wire_sales(&ui, &controller);
    wire_payments(&ui, &controller);
    wire_rental_items(&ui, &controller);
    wire_rentals(&ui, &controller);
    wire_deliverers(&ui, &controller);
    wire_deliveries(&ui, &controller);
    wire_cash_flow(&ui, &controller);
    wire_reports(&ui, &controller);
    wire_issuer(&ui, &controller);
    wire_settings(&ui, &controller);

    if let Some(session) = session {
        wire_multiuser(&ui, &controller, session);
    }

    ui.run()
}

fn wire_multiuser(
    ui: &MainWindow,
    controller: &Rc<RefCell<Controller>>,
    session: AuthenticatedSession,
) {
    let is_admin = session.login.user.role == Role::Admin;
    ui.set_is_multiuser(true);
    ui.set_is_admin(is_admin);
    ui.set_current_user_label(session.login.user.full_name.clone().into());
    ui.set_current_user_role(session.login.user.role.label().into());
    ui.set_sync_status("Conectado em tempo real".into());

    // Callback disparado na thread da UI quando um evento SSE chega do servidor.
    {
        let weak = ui.as_weak();
        let c = Rc::clone(controller);
        ui.on_sync_refresh(move || {
            if let Some(ui) = weak.upgrade() {
                refresh_or_report(&ui, &c);
            }
        });
    }

    // Assinatura SSE em background: notifica a thread da UI sem travar a interface
    // e detecta automaticamente quando o servidor fica offline ou reconecta.
    {
        let sse_client = session.client.clone();
        let server_url = sse_client.base_url().to_owned();
        let weak_events = ui.as_weak();
        let weak_status = ui.as_weak();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(async move {
                    let mut had_offline = false;
                    sse_client
                        .listen_events_with_status(
                            move |event| {
                                let stamp = chrono::Local::now().format("%H:%M:%S").to_string();
                                let weak_ui = weak_events.clone();
                                let is_user_event = matches!(
                                    event,
                                    gestao_comercial_protocol::ServerEvent::UserChanged { .. }
                                );
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = weak_ui.upgrade() {
                                        ui.set_server_offline(false);
                                        ui.set_sync_status(
                                            format!("Sincronizado às {stamp}").into(),
                                        );
                                        ui.invoke_sync_refresh();
                                        if is_user_event && ui.get_is_admin() {
                                            ui.invoke_refresh_users();
                                        }
                                    }
                                });
                            },
                            move |state| {
                                let weak_ui = weak_status.clone();
                                let url = server_url.clone();
                                let stamp = chrono::Local::now().format("%H:%M:%S").to_string();
                                let reconnected = matches!(state, ConnectionState::Connected)
                                    && had_offline;
                                if matches!(state, ConnectionState::Offline) {
                                    had_offline = true;
                                }
                                let _ = slint::invoke_from_event_loop(move || {
                                    let Some(ui) = weak_ui.upgrade() else { return };
                                    match state {
                                        ConnectionState::Connected => {
                                            ui.set_server_offline(false);
                                            if reconnected {
                                                ui.set_sync_status(
                                                    format!("Reconectado às {stamp}").into(),
                                                );
                                                ui.invoke_sync_refresh();
                                                if ui.get_is_admin() {
                                                    ui.invoke_refresh_users();
                                                }
                                            } else {
                                                ui.set_sync_status(
                                                    "Conectado em tempo real".into(),
                                                );
                                            }
                                        }
                                        ConnectionState::Offline => {
                                            ui.set_server_offline(true);
                                            ui.set_server_offline_message(
                                                format!(
                                                    "A conexão com o servidor ({url}) foi perdida. Verifique se o servidor está ativo — tentando reconectar automaticamente..."
                                                )
                                                .into(),
                                            );
                                            ui.set_sync_status("● Servidor offline".into());
                                        }
                                        ConnectionState::SessionExpired => {
                                            ui.set_server_offline(true);
                                            ui.set_server_offline_message(
                                                "Sessão expirada no servidor. Feche o aplicativo e faça login novamente."
                                                    .into(),
                                            );
                                            ui.set_sync_status("● Sessão expirada".into());
                                        }
                                    }
                                });
                            },
                        )
                        .await;
                });
            }
        });
    }

    // Gerenciamento de usuários (exclusivo Admin).
    {
        let client = session.client.clone();
        let weak = ui.as_weak();
        ui.on_refresh_users(move || {
            fetch_users_async(client.clone(), weak.clone());
        });
    }

    {
        let client = session.client.clone();
        let weak = ui.as_weak();
        ui.on_create_user(move || {
            let Some(ui) = weak.upgrade() else { return };
            let role = match ui.get_new_user_role_index() {
                0 => Role::Admin,
                1 => Role::Manager,
                _ => Role::Operator,
            };
            let req = CreateUserRequest {
                username: ui.get_new_user_username().to_string(),
                full_name: ui.get_new_user_fullname().to_string(),
                password: ui.get_new_user_password().to_string(),
                role,
            };
            let c = client.clone();
            let weak_ui = ui.as_weak();
            spawn_async(
                async move { c.create_user(&req).await },
                move |outcome| {
                    let _ = slint::invoke_from_event_loop(move || {
                        let Some(ui) = weak_ui.upgrade() else { return };
                        match outcome {
                            Ok(created) => {
                                ui.set_new_user_username("".into());
                                ui.set_new_user_fullname("".into());
                                ui.set_new_user_password("".into());
                                ui.set_user_form_open(false);
                                show_message(
                                    &ui,
                                    &format!("Usuário '{}' criado com sucesso.", created.username),
                                    false,
                                );
                                ui.invoke_refresh_users();
                            }
                            Err(err) => show_message(&ui, &err, true),
                        }
                    });
                },
            );
        });
    }

    {
        let client = session.client.clone();
        let weak = ui.as_weak();
        ui.on_update_user(move || {
            let Some(ui) = weak.upgrade() else { return };
            let id_str = ui.get_edit_user_id();
            let Ok(user_id) = uuid::Uuid::parse_str(id_str.as_str()) else { return };
            let role = match ui.get_edit_user_role_index() {
                0 => Role::Admin,
                1 => Role::Manager,
                _ => Role::Operator,
            };
            let raw_pw = ui.get_edit_user_password().to_string();
            let new_password = if raw_pw.trim().is_empty() {
                None
            } else {
                Some(raw_pw)
            };
            let req = UpdateUserRequest {
                full_name: ui.get_edit_user_fullname().to_string(),
                role,
                new_password,
                expected_version: Some(i64::from(ui.get_edit_user_version())),
            };
            let c = client.clone();
            let weak_ui = ui.as_weak();
            spawn_async(
                async move { c.update_user(user_id, &req).await },
                move |outcome| {
                    let _ = slint::invoke_from_event_loop(move || {
                        let Some(ui) = weak_ui.upgrade() else { return };
                        match outcome {
                            Ok(updated) => {
                                ui.set_edit_user_id("".into());
                                ui.set_edit_user_password("".into());
                                ui.set_user_form_open(false);
                                show_message(
                                    &ui,
                                    &format!("Usuário '{}' atualizado com sucesso.", updated.username),
                                    false,
                                );
                                ui.invoke_refresh_users();
                            }
                            Err(err) => show_message(&ui, &err, true),
                        }
                    });
                },
            );
        });
    }

    {
        let client = session.client.clone();
        let weak = ui.as_weak();
        ui.on_toggle_user(move |id: SharedString, active: bool, version: i32| {
            let Ok(user_id) = uuid::Uuid::parse_str(id.as_str()) else { return };
            let c = client.clone();
            let weak_ui = weak.clone();
            let req = SetActiveRequest {
                active,
                expected_version: Some(i64::from(version)),
            };
            spawn_async(
                async move { c.set_user_active(user_id, &req).await },
                move |outcome| {
                    let _ = slint::invoke_from_event_loop(move || {
                        let Some(ui) = weak_ui.upgrade() else { return };
                        match outcome {
                            Ok(updated) => {
                                if ui.get_edit_user_id() == updated.id.to_string().as_str() {
                                    ui.set_edit_user_active(updated.active);
                                    ui.set_edit_user_version(updated.version as i32);
                                }
                                let label = if updated.active { "ativado" } else { "com acesso revogado" };
                                show_message(
                                    &ui,
                                    &format!("Usuário '{}' {label}.", updated.username),
                                    false,
                                );
                                ui.invoke_refresh_users();
                            }
                            Err(err) => show_message(&ui, &err, true),
                        }
                    });
                },
            );
        });
    }

    if is_admin {
        fetch_users_async(session.client, ui.as_weak());
    }
}

fn fetch_users_async(client: ApiClient, weak: slint::Weak<MainWindow>) {
    spawn_async(
        async move { client.list_users().await },
        move |outcome| {
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = weak.upgrade() else { return };
                match outcome {
                    Ok(users) => {
                        let rows: Vec<UserRow> = users.into_iter().map(user_dto_to_row).collect();
                        ui.set_admin_users(model(rows));
                    }
                    Err(err) => show_message(&ui, &err, true),
                }
            });
        },
    );
}

fn user_dto_to_row(u: UserDto) -> UserRow {
    let role_index = match u.role {
        Role::Admin => 0,
        Role::Manager => 1,
        Role::Operator => 2,
    };
    UserRow {
        id: u.id.to_string().into(),
        username: u.username.into(),
        full_name: u.full_name.into(),
        role: u.role.label().into(),
        role_index,
        status: if u.active { "Ativo" } else { "Inativo" }.into(),
        active: u.active,
        version: u.version as i32,
    }
}

fn shared_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    match RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|err| err.to_string())
    }) {
        Ok(rt) => Ok(rt),
        Err(err) => Err(err.clone()),
    }
}

fn spawn_async<T, F, C>(future: F, on_complete: C)
where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T, crate::api_client::ApiClientError>> + Send + 'static,
    C: FnOnce(Result<T, String>) + Send + 'static,
{
    match shared_runtime() {
        Ok(rt) => {
            rt.spawn(async move {
                let outcome = future.await.map_err(|err| err.to_string());
                on_complete(outcome);
            });
        }
        Err(err) => on_complete(Err(err)),
    }
}

// ---------- Navegação ----------

fn wire_navigation(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_navigate(move |key: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        show_message(&ui, "", false);
        reset_tabs(&ui);
        reset_confirmations(&ui);
        match key.as_str() {
            "categories" => {
                ui.set_page("products".into());
                ui.set_product_tab(2);
            }
            "cash-accounts" => {
                ui.set_page("cash-flow".into());
                ui.set_cash_tab(3);
            }
            "cash-categories" => {
                ui.set_page("cash-flow".into());
                ui.set_cash_tab(4);
            }
            other => {
                ui.set_page(page_for(other).into());
            }
        }
        refresh_or_report(&ui, &c);
    });

    let weak = ui.as_weak();
    ui.on_escape_pressed(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.get_message().is_empty() {
            show_message(&ui, "", false);
        }
        match ui.get_page().as_str() {
            "orders" => {
                if ui.get_order_quick_customer_open() {
                    ui.set_order_quick_customer_open(false);
                } else if ui.get_order_customer_picker_open() {
                    ui.set_order_customer_picker_open(false);
                } else if ui.get_order_tab() != 0 {
                    ui.set_order_tab(0);
                }
            }
            "products" => {
                if ui.get_product_tab() == 1 {
                    ui.set_product_tab(0);
                } else if ui.get_product_tab() == 2 && ui.get_category_tab() != 0 {
                    ui.set_category_tab(0);
                }
            }
            "stock" => ui.set_stock_tab(0),
            "customers" => ui.set_customer_tab(0),
            "sales" => ui.set_sale_tab(0),
            "payments" => ui.set_payment_tab(0),
            "rental-items" => ui.set_rental_item_tab(0),
            "rentals" => ui.set_rental_tab(0),
            "deliverers" => ui.set_deliverer_tab(0),
            "deliveries" => ui.set_delivery_tab(0),
            "cash-flow" => {
                if ui.get_cash_tab() == 3 && ui.get_cash_account_tab() != 0 {
                    ui.set_cash_account_tab(0);
                } else if ui.get_cash_tab() == 4 && ui.get_cash_category_tab() != 0 {
                    ui.set_cash_category_tab(0);
                }
            }
            _ => {}
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_quick_action(move |action: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        reset_tabs(&ui);
        reset_confirmations(&ui);
        match action.as_str() {
            "new-order" => {
                ui.set_page("orders".into());
                refresh_or_report(&ui, &c);
                clear_order_form(&ui);
                ui.set_order_tab(1);
            }
            "new-rental" => {
                ui.set_page("rentals".into());
                refresh_or_report(&ui, &c);
                clear_rental_form(&ui);
                ui.set_rental_tab(1);
            }
            "payments" => {
                ui.set_page("payments".into());
                clear_payment_selection(&ui);
                refresh_or_report(&ui, &c);
            }
            "new-cash-movement" => {
                ui.set_page("cash-flow".into());
                refresh_or_report(&ui, &c);
                ui.set_cash_tab(2);
            }
            "new-customer" => {
                ui.set_page("customers".into());
                refresh_or_report(&ui, &c);
                clear_customer_form(&ui);
                ui.set_customer_tab(1);
            }
            _ => {}
        }
    });
}

fn wire_dashboard(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    {
        let weak = ui.as_weak();
        let c = Rc::clone(controller);
        ui.on_dash_scope_changed(move |idx: i32| {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_dash_scope_index(idx);
            refresh_or_report(&ui, &c);
        });
    }

    {
        let weak = ui.as_weak();
        let c = Rc::clone(controller);
        ui.on_dash_period_changed(move |idx: i32| {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_dash_period_index(idx);
            ui.set_dash_sales_chart_period(idx);
            ui.set_dash_rentals_chart_period(idx);
            refresh_or_report(&ui, &c);
        });
    }

    {
        let weak = ui.as_weak();
        let c = Rc::clone(controller);
        ui.on_dash_sales_chart_period_changed(move |idx: i32| {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_dash_sales_chart_period(idx);
            refresh_or_report(&ui, &c);
        });
    }

    {
        let weak = ui.as_weak();
        let c = Rc::clone(controller);
        ui.on_dash_rentals_chart_period_changed(move |idx: i32| {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_dash_rentals_chart_period(idx);
            refresh_or_report(&ui, &c);
        });
    }

    {
        let weak = ui.as_weak();
        let c = Rc::clone(controller);
        ui.on_dash_refresh(move || {
            let Some(ui) = weak.upgrade() else { return };
            refresh_or_report(&ui, &c);
        });
    }

    {
        let weak = ui.as_weak();
        let c = Rc::clone(controller);
        ui.on_dash_open_alert(move |target: SharedString| {
            let Some(ui) = weak.upgrade() else { return };
            reset_tabs(&ui);
            reset_confirmations(&ui);
            match target.as_str() {
                "late-rentals" => {
                    ui.set_rental_status_filter(1);
                    ui.set_page("rentals".into());
                }
                "active-rentals" | "returning-soon" => {
                    ui.set_rental_status_filter(2);
                    ui.set_page("rentals".into());
                }
                "out-of-stock" => {
                    ui.set_stock_only_low(true);
                    ui.set_page("stock".into());
                }
                "pending-deliveries" => {
                    ui.set_page("deliveries".into());
                }
                _ => {
                    ui.set_page("dashboard".into());
                }
            }
            refresh_or_report(&ui, &c);
        });
    }
}

// ---------- Produtos ----------

fn wire_products(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_search_products(move || {
        let Some(ui) = weak.upgrade() else { return };
        let search = ui.get_product_search();
        let outcome = c.borrow_mut().product_rows(search.as_str());
        match outcome {
            Ok(rows) => ui.set_products(model(rows)),
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    ui.on_new_product(move || {
        if let Some(ui) = weak.upgrade() {
            clear_product_form(&ui);
            ui.set_product_active(true);
            ui.set_product_tab(1);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_product(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().load_product(id.as_str());
        match outcome {
            Ok(form) => {
                fill_product_form(&ui, &form);
                let is_active = ui
                    .get_products()
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.status == "Ativo")
                    .unwrap_or(true);
                ui.set_product_active(is_active);
                let stock = c.borrow_mut().product_stock(id.as_str()).unwrap_or_default();
                ui.set_product_stock(stock.into());
                ui.set_product_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_product(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = product_form_from_ui(&ui);
        let outcome = c.borrow_mut().save_product(form);
        if outcome.is_ok() {
            clear_product_form(&ui);
            ui.set_product_tab(0);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_toggle_product(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().toggle_product(id.as_str());
        if outcome.is_ok() {
            ui.set_product_active(!ui.get_product_active());
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_switch_product_tab(move |tab: i32| {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_product_tab(tab);
        ui.set_category_tab(0);
        refresh_or_report(&ui, &c);
    });

    let weak = ui.as_weak();
    ui.on_escape_pressed(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.get_message().is_empty() {
            show_message(&ui, "", false);
        }
        match ui.get_page().as_str() {
            "orders" => {
                if ui.get_order_quick_customer_open() {
                    ui.set_order_quick_customer_open(false);
                } else if ui.get_order_customer_picker_open() {
                    ui.set_order_customer_picker_open(false);
                } else if ui.get_order_tab() != 0 {
                    ui.set_order_tab(0);
                }
            }
            "products" => {
                if ui.get_product_tab() == 1 {
                    ui.set_product_tab(0);
                } else if ui.get_product_tab() == 2 && ui.get_category_tab() != 0 {
                    ui.set_category_tab(0);
                }
            }
            "stock" => ui.set_stock_tab(0),
            "customers" => ui.set_customer_tab(0),
            "sales" => ui.set_sale_tab(0),
            "payments" => ui.set_payment_tab(0),
            "rental-items" => ui.set_rental_item_tab(0),
            "rentals" => ui.set_rental_tab(0),
            "deliverers" => ui.set_deliverer_tab(0),
            "deliveries" => ui.set_delivery_tab(0),
            "cash-flow" => {
                if ui.get_cash_tab() == 3 && ui.get_cash_account_tab() != 0 {
                    ui.set_cash_account_tab(0);
                } else if ui.get_cash_tab() == 4 && ui.get_cash_category_tab() != 0 {
                    ui.set_cash_category_tab(0);
                }
            }
            _ => {}
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_open_product_stock(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        reset_tabs(&ui);
        reset_confirmations(&ui);
        ui.set_page("stock".into());
        ui.set_stock_op_mode(0);
        let outcome = c.borrow_mut().select_stock_item(id.as_str());
        match outcome {
            Ok((label, rows)) => {
                let current = c.borrow_mut().product_stock_value(id.as_str()).unwrap_or(0);
                ui.set_stock_selected_id(id);
                ui.set_stock_selected_label(label.into());
                ui.set_stock_selected_current(current as i32);
                ui.set_movements(model(rows));
                ui.set_stock_tab(1);
                refresh_or_report(&ui, &c);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });
}

// ---------- Categorias ----------

fn wire_categories(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    ui.on_new_category(move || {
        if let Some(ui) = weak.upgrade() {
            clear_category_form(&ui);
            ui.set_category_active(true);
            ui.set_category_tab(1);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_category(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let name = c.borrow().category_name(id.as_str());
        match name {
            Some(name) => {
                ui.set_category_id(id.clone());
                ui.set_category_name(name.into());
                let is_active = ui
                    .get_categories()
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.status == "Ativo")
                    .unwrap_or(true);
                ui.set_category_active(is_active);
                ui.set_category_tab(1);
                show_message(&ui, "", false);
            }
            None => show_message(&ui, "Categoria não encontrada.", true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_category(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_category_id();
        let name = ui.get_category_name();
        let outcome = c.borrow_mut().save_category(id.as_str(), name.as_str());
        if outcome.is_ok() {
            clear_category_form(&ui);
            ui.set_category_tab(0);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_toggle_category(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().toggle_category(id.as_str());
        if outcome.is_ok() {
            ui.set_category_active(!ui.get_category_active());
        }
        report(&ui, &c, outcome);
    });
}

// ---------- Estoque ----------

fn wire_stock(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_search_stock(move || {
        let Some(ui) = weak.upgrade() else { return };
        let search = ui.get_stock_search();
        let only_low = ui.get_stock_only_low();
        let outcome = c
            .borrow_mut()
            .stock_items_filtered(search.as_str(), only_low);
        match outcome {
            Ok(rows) => ui.set_stock_items(model(rows)),
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_stock_item(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().select_stock_item(id.as_str());
        match outcome {
            Ok((label, rows)) => {
                let current = c.borrow_mut().product_stock_value(id.as_str()).unwrap_or(0);
                ui.set_stock_selected_id(id);
                ui.set_stock_selected_label(label.into());
                ui.set_stock_selected_current(current as i32);
                ui.set_confirm_stock_adjust(false);
                ui.set_movements(model(rows));
                ui.set_stock_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_stock_entry(move || {
        if let Some(ui) = weak.upgrade() {
            stock_action(&ui, &c, StockAction::Entry);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_stock_exit(move || {
        if let Some(ui) = weak.upgrade() {
            stock_action(&ui, &c, StockAction::Exit);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_stock_adjust(move || {
        if let Some(ui) = weak.upgrade() {
            stock_action(&ui, &c, StockAction::Adjust);
        }
    });
}

// ---------- Clientes ----------

fn wire_customers(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    ui.on_new_customer(move || {
        if let Some(ui) = weak.upgrade() {
            clear_customer_form(&ui);
            ui.set_customer_active(true);
            ui.set_customer_tab(1);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_search_customers(move || {
        let Some(ui) = weak.upgrade() else { return };
        let search = ui.get_customer_search();
        let outcome = c.borrow_mut().customer_rows(search.as_str());
        match outcome {
            Ok(rows) => ui.set_customers(model(rows)),
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_customer(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().load_customer(id.as_str());
        match outcome {
            Ok(form) => {
                fill_customer_form(&ui, &form);
                let is_active = ui
                    .get_customers()
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.status == "Ativo")
                    .unwrap_or(true);
                ui.set_customer_active(is_active);
                ui.set_customer_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_customer(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = customer_form_from_ui(&ui);
        let outcome = c.borrow_mut().save_customer(form);
        if outcome.is_ok() {
            clear_customer_form(&ui);
            ui.set_customer_tab(0);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_toggle_customer(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().toggle_customer(id.as_str());
        if outcome.is_ok() {
            ui.set_customer_active(!ui.get_customer_active());
        }
        report(&ui, &c, outcome);
    });
}

// ---------- Pedidos ----------

fn wire_orders(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_search_orders(move || {
        let Some(ui) = weak.upgrade() else { return };
        let search = ui.get_order_search();
        let status = ui.get_order_status_filter();
        let outcome = c.borrow_mut().order_rows_filtered(search.as_str(), status);
        match outcome {
            Ok(rows) => ui.set_orders(model(rows)),
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_new_order(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = c.borrow_mut().load_lookups();
            clear_order_form(&ui);
            ui.set_order_tab(1);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_order(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().load_order(id.as_str());
        match outcome {
            Ok(view) => {
                fill_order_form(&ui, &view.form);
                sync_order_customer_display(&ui, &c.borrow(), view.form.customer_index);
                set_order_state(&ui, &view);
                ui.set_order_step(1);
                ui.set_order_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_search_order_customers(move || {
        let Some(ui) = weak.upgrade() else { return };
        let query = ui.get_order_customer_search();
        if !query.chars().any(|ch| ch.is_alphanumeric()) {
            ui.set_order_customer_matches(model(Vec::new()));
            return;
        }
        let matches = c.borrow().search_order_customers(query.as_str());
        ui.set_order_customer_matches(model(matches));
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_order_customer(move |index: i32| {
        let Some(ui) = weak.upgrade() else { return };
        apply_selected_order_customer(&ui, &c.borrow(), index, true);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_quick_customer(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = CustomerForm {
            name: ui.get_quick_customer_name().to_string(),
            person_index: 0,
            phone: ui.get_quick_customer_phone().to_string(),
            street: ui.get_quick_customer_street().to_string(),
            neighborhood: ui.get_quick_customer_neighborhood().to_string(),
            city: ui.get_quick_customer_city().to_string(),
            ..CustomerForm::default()
        };
        let has_new_address = !form.street.trim().is_empty()
            || !form.neighborhood.trim().is_empty()
            || !form.city.trim().is_empty();
        let outcome = c.borrow_mut().save_quick_customer(form);
        match outcome {
            Ok((index, message)) => {
                clear_quick_customer_form(&ui);
                ui.set_order_quick_customer_open(false);
                {
                    let ctrl = c.borrow();
                    ui.set_customer_options(model(ctrl.customer_options()));
                    apply_selected_order_customer(&ui, &ctrl, index, has_new_address);
                }
                show_message(&ui, &message, false);
            }
            Err(error) => {
                ui.set_quick_customer_error(error.as_str().into());
            }
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_order(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !validate_order_header(&ui) {
            show_message(
                &ui,
                "Preencha os campos obrigatórios destacados antes de continuar.",
                true,
            );
            return;
        }
        let was_new = ui.get_order_id().is_empty();
        let form = order_form_from_ui(&ui);
        let outcome = c.borrow_mut().save_order(form);
        match outcome {
            Ok(id) => {
                ui.set_order_id(id.as_str().into());
                ui.set_order_step(1);
                let text = if was_new {
                    "Pedido criado. Agora adicione os itens."
                } else {
                    "Alterações do pedido salvas."
                };
                report(&ui, &c, Ok(text.to_owned()));
            }
            Err(error) => report(&ui, &c, Err(error)),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_order_discount(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = order_form_from_ui(&ui);
        let outcome = c
            .borrow_mut()
            .save_order(form)
            .map(|_| "Desconto aplicado ao pedido.".to_owned());
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_add_order_item(move || {
        let Some(ui) = weak.upgrade() else { return };
        let order_id = ui.get_order_id();
        let item = item_form_from_ui(&ui);
        let outcome = c
            .borrow_mut()
            .add_order_item(order_id.as_str(), item)
            .map(|()| "Item incluído.".to_owned());
        if outcome.is_ok() {
            clear_item_form(&ui);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_remove_order_item(move |position: i32| {
        let Some(ui) = weak.upgrade() else { return };
        let order_id = ui.get_order_id();
        let outcome = c
            .borrow_mut()
            .remove_order_item(order_id.as_str(), position)
            .map(|()| "Item removido.".to_owned());
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_confirm_order(move || {
        let Some(ui) = weak.upgrade() else { return };
        let order_id = ui.get_order_id();
        let outcome = c.borrow_mut().confirm_order_to_sale(order_id.as_str());
        match outcome {
            Ok((sale_id, text)) => {
                clear_order_form(&ui);
                ui.set_order_tab(0);
                reset_confirmations(&ui);
                ui.set_page("sales".into());
                ui.set_sale_id(sale_id.as_str().into());
                ui.set_sale_tab(1);
                report(&ui, &c, Ok(text));
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_cancel_order(move || {
        let Some(ui) = weak.upgrade() else { return };
        let order_id = ui.get_order_id();
        let outcome = c.borrow_mut().cancel_order(order_id.as_str());
        if outcome.is_ok() {
            ui.set_confirm_cancel_order(false);
            ui.set_order_tab(0);
        }
        report(&ui, &c, outcome);
    });
}

// ---------- Vendas ----------

fn wire_sales(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_search_sales(move || {
        let Some(ui) = weak.upgrade() else { return };
        let search = ui.get_sale_search();
        let status = ui.get_sale_status_filter();
        let outcome = c.borrow_mut().sale_rows_filtered(search.as_str(), status);
        match outcome {
            Ok(rows) => {
                ui.set_sales(model(rows));
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_sale(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().load_sale(id.as_str());
        match outcome {
            Ok(view) => {
                ui.set_sale_id(id);
                set_sale_state(&ui, &view);
                ui.set_sale_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_complete_sale(move || {
        let Some(ui) = weak.upgrade() else { return };
        let sale_id = ui.get_sale_id();
        let outcome = c.borrow_mut().complete_sale(sale_id.as_str());
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_cancel_sale(move || {
        let Some(ui) = weak.upgrade() else { return };
        let sale_id = ui.get_sale_id();
        let reason = ui.get_sale_cancel_reason();
        let outcome = c.borrow_mut().cancel_sale(sale_id.as_str(), reason.as_str());
        if outcome.is_ok() {
            ui.set_sale_cancel_reason("".into());
            ui.set_confirm_cancel_sale(false);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_open_sale_payment(move || {
        let Some(ui) = weak.upgrade() else { return };
        let sale_id = ui.get_sale_id();
        if sale_id.is_empty() {
            return;
        }
        reset_tabs(&ui);
        reset_confirmations(&ui);
        ui.set_page("payments".into());
        ui.set_pay_source_tab(0);
        ui.set_pay_sale_id(sale_id);
        ui.set_pay_amount("".into());
        ui.set_pay_account_index(0);
        ui.set_pay_notes("".into());
        ui.set_payment_tab(1);
        refresh_or_report(&ui, &c);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_print_sale_receipt(move || {
        let Some(ui) = weak.upgrade() else { return };
        let sale_id = ui.get_sale_id();
        if sale_id.is_empty() {
            return;
        }
        match c.borrow_mut().print_sale_receipt(sale_id.as_str(), None, None) {
            Ok(msg) => show_message(&ui, &msg, false),
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    ui.on_escape_pressed(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.get_message().is_empty() {
            show_message(&ui, "", false);
        }
        match ui.get_page().as_str() {
            "orders" => {
                if ui.get_order_quick_customer_open() {
                    ui.set_order_quick_customer_open(false);
                } else if ui.get_order_customer_picker_open() {
                    ui.set_order_customer_picker_open(false);
                } else if ui.get_order_tab() != 0 {
                    ui.set_order_tab(0);
                }
            }
            "products" => {
                if ui.get_product_tab() == 1 {
                    ui.set_product_tab(0);
                } else if ui.get_product_tab() == 2 && ui.get_category_tab() != 0 {
                    ui.set_category_tab(0);
                }
            }
            "stock" => ui.set_stock_tab(0),
            "customers" => ui.set_customer_tab(0),
            "sales" => ui.set_sale_tab(0),
            "payments" => ui.set_payment_tab(0),
            "rental-items" => ui.set_rental_item_tab(0),
            "rentals" => ui.set_rental_tab(0),
            "deliverers" => ui.set_deliverer_tab(0),
            "deliveries" => ui.set_delivery_tab(0),
            "cash-flow" => {
                if ui.get_cash_tab() == 3 && ui.get_cash_account_tab() != 0 {
                    ui.set_cash_account_tab(0);
                } else if ui.get_cash_tab() == 4 && ui.get_cash_category_tab() != 0 {
                    ui.set_cash_category_tab(0);
                }
            }
            _ => {}
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_open_sale_delivery(move || {
        let Some(ui) = weak.upgrade() else { return };
        let sale_id = ui.get_sale_id();
        let existing_delivery_id = ui.get_sale_existing_delivery_id();
        reset_tabs(&ui);
        reset_confirmations(&ui);
        ui.set_page("deliveries".into());

        if !existing_delivery_id.is_empty() {
            ui.set_delivery_id(existing_delivery_id);
            ui.set_delivery_tab(1);
            refresh_or_report(&ui, &c);
        } else {
            clear_delivery_selection(&ui);
            clear_new_delivery_form(&ui);
            let order_index = c
                .borrow_mut()
                .delivery_order_index_for_sale(sale_id.as_str())
                .unwrap_or(-1);
            ui.set_delivery_tab(1);
            refresh_or_report(&ui, &c);
            ui.set_delivery_new_order_index(order_index);
            if order_index >= 0 {
                show_message(
                    &ui,
                    "Pedido da venda selecionado. Informe taxa/agendamento (opcionais) e clique em Criar entrega.",
                    false,
                );
            }
        }
    });
}

// ---------- Pagamentos ----------

fn wire_payments(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_refresh_payments(move || {
        if let Some(ui) = weak.upgrade() {
            report(&ui, &c, Ok("Recebimentos atualizados.".to_owned()));
        }
    });

    let weak = ui.as_weak();
    ui.on_switch_payment_source(move |tab: i32| {
        if let Some(ui) = weak.upgrade() {
            ui.set_pay_source_tab(tab);
            ui.set_payment_tab(0);
            clear_payment_selection(&ui);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_payment_sale(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().load_payment_view(id.as_str());
        match outcome {
            Ok(view) => {
                ui.set_pay_source_tab(0);
                ui.set_pay_sale_id(id);
                set_pay_state(&ui, &view);
                ui.set_payment_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_payment_rental(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().load_rental_payment_view(id.as_str());
        match outcome {
            Ok(view) => {
                ui.set_pay_source_tab(1);
                ui.set_pay_sale_id(id);
                set_pay_state(&ui, &view);
                ui.set_payment_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_register_payment(move || {
        let Some(ui) = weak.upgrade() else { return };
        let target_id = ui.get_pay_sale_id();
        let source_tab = ui.get_pay_source_tab();
        let amount = ui.get_pay_amount();
        let method = ui.get_pay_method_index();
        let account = ui.get_pay_account_index();
        let notes = ui.get_pay_notes();
        let outcome = if source_tab == 1 {
            c.borrow_mut().rental_pay_in_account(
                target_id.as_str(),
                method,
                amount.as_str(),
                notes.as_str(),
                account,
            )
        } else {
            c.borrow_mut().register_payment_in_account(
                target_id.as_str(),
                method,
                amount.as_str(),
                notes.as_str(),
                account,
            )
        };
        let outcome = outcome.map(|text| {
            ui.set_pay_amount("".into());
            ui.set_pay_account_index(0);
            ui.set_pay_notes("".into());
            let still_open = if source_tab == 1 {
                c.borrow_mut()
                    .load_rental_payment_view(target_id.as_str())
                    .map(|view| view.has_balance)
                    .unwrap_or(false)
            } else {
                c.borrow_mut()
                    .load_payment_view(target_id.as_str())
                    .map(|view| view.has_balance)
                    .unwrap_or(false)
            };
            if !still_open {
                clear_payment_selection(&ui);
                ui.set_payment_tab(0);
                format!("{text} Saldo totalmente quitado!")
            } else {
                text
            }
        });
        report(&ui, &c, outcome);
    });
}

// ---------- Itens de locação ----------

fn wire_rental_items(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_refresh_rental_items(move || {
        if let Some(ui) = weak.upgrade() {
            report(&ui, &c, Ok("Itens de locação atualizados.".to_owned()));
        }
    });

    let weak = ui.as_weak();
    ui.on_new_rental_item(move || {
        if let Some(ui) = weak.upgrade() {
            clear_rental_item_form(&ui);
            ui.set_rental_item_active(true);
            ui.set_rental_item_tab(1);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_rental_item(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().load_rental_item(id.as_str());
        match outcome {
            Ok(form) => {
                fill_rental_item_form(&ui, &form);
                let is_active = ui
                    .get_rental_items()
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.status == "Ativo")
                    .unwrap_or(true);
                ui.set_rental_item_active(is_active);
                ui.set_rental_item_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_rental_item(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = rental_item_form_from_ui(&ui);
        let outcome = c.borrow_mut().save_rental_item(form);
        if outcome.is_ok() {
            clear_rental_item_form(&ui);
            ui.set_rental_item_tab(0);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_toggle_rental_item(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().toggle_rental_item(id.as_str());
        if outcome.is_ok() {
            ui.set_rental_item_active(!ui.get_rental_item_active());
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_add_rental_units(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_rental_item_id();
        let units = ui.get_rental_item_units();
        let reason = ui.get_rental_item_reason();
        let outcome = c.borrow_mut().change_rental_units(
            id.as_str(),
            units.as_str(),
            reason.as_str(),
            true,
        );
        if outcome.is_ok() {
            ui.set_rental_item_units("".into());
            ui.set_rental_item_reason("".into());
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_write_off_rental_units(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_rental_item_id();
        let units = ui.get_rental_item_units();
        let reason = ui.get_rental_item_reason();
        let outcome = c.borrow_mut().change_rental_units(
            id.as_str(),
            units.as_str(),
            reason.as_str(),
            false,
        );
        if outcome.is_ok() {
            ui.set_rental_item_units("".into());
            ui.set_rental_item_reason("".into());
        }
        report(&ui, &c, outcome);
    });
}

// ---------- Locações ----------

fn wire_rentals(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_search_rentals(move || {
        let Some(ui) = weak.upgrade() else { return };
        let search = ui.get_rental_search();
        let status = ui.get_rental_status_filter();
        let outcome = c.borrow_mut().rental_rows_filtered(search.as_str(), status);
        match outcome {
            Ok(rows) => ui.set_rentals(model(rows)),
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let cal_ym: Rc<RefCell<(i32, u32)>> = {
        let today = controller.borrow().now().date();
        Rc::new(RefCell::new((today.year(), today.month())))
    };

    let sync_rental_combined = |ui: &MainWindow| {
        let p = combine_datetime_parts(
            ui.get_rental_pickup_date().as_str(),
            ui.get_rental_pickup_time().as_str(),
        );
        let e = combine_datetime_parts(
            ui.get_rental_expected_date().as_str(),
            ui.get_rental_expected_time().as_str(),
        );
        ui.set_rental_pickup(p.into());
        ui.set_rental_expected(e.into());
    };

    let refresh_calendar = |ui: &MainWindow, c: &Controller, ym: (i32, u32)| {
        let today = c.now().date();
        let target = ui.get_rental_cal_open();
        let selected = if target == 1 {
            parse_br_date(ui.get_rental_pickup_date().as_str())
        } else {
            parse_br_date(ui.get_rental_expected_date().as_str())
        };
        let (title, days) = calendar_month_grid(ym.0, ym.1, today, selected);
        ui.set_rental_cal_title(title.into());
        ui.set_rental_cal_days(model(days));
    };

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_apply_period_preset(move |preset: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let (pickup, expected) = c.borrow().rental_period_preset(preset.as_str());
        let (pd, pt) = split_datetime_parts(&pickup);
        let (ed, et) = split_datetime_parts(&expected);
        ui.set_rental_pickup_date(pd.into());
        ui.set_rental_pickup_time(pt.into());
        ui.set_rental_expected_date(ed.into());
        ui.set_rental_expected_time(et.into());
        ui.set_rental_pickup(pickup.as_str().into());
        ui.set_rental_expected(expected.as_str().into());
        ui.set_rental_cal_open(0);
    });

    let weak = ui.as_weak();
    ui.on_rental_datetime_edited(move || {
        let Some(ui) = weak.upgrade() else { return };
        sync_rental_combined(&ui);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_toggle_auto_now(move || {
        let Some(ui) = weak.upgrade() else { return };
        let next = !ui.get_rental_auto_now();
        ui.set_rental_auto_now(next);
        if next {
            let now = c.borrow().now();
            ui.set_rental_pickup_date(now.format("%d/%m/%Y").to_string().into());
            ui.set_rental_pickup_time(now.format("%H:%M").to_string().into());
            sync_rental_combined(&ui);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let ym_ref = Rc::clone(&cal_ym);
    ui.on_rental_cal_open_for(move |target: i32| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_rental_cal_open() == target {
            ui.set_rental_cal_open(0);
            return;
        }
        ui.set_rental_cal_open(target);
        let ctrl = c.borrow();
        let seed_date = if target == 1 {
            parse_br_date(ui.get_rental_pickup_date().as_str())
        } else {
            parse_br_date(ui.get_rental_expected_date().as_str())
        }
        .unwrap_or_else(|| ctrl.now().date());
        let ym = (seed_date.year(), seed_date.month());
        *ym_ref.borrow_mut() = ym;
        refresh_calendar(&ui, &ctrl, ym);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let ym_ref = Rc::clone(&cal_ym);
    ui.on_rental_cal_nav(move |delta: i32| {
        let Some(ui) = weak.upgrade() else { return };
        let next_ym = {
            let mut ym = ym_ref.borrow_mut();
            *ym = shift_month(ym.0, ym.1, delta);
            *ym
        };
        refresh_calendar(&ui, &c.borrow(), next_ym);
    });

    let weak = ui.as_weak();
    ui.on_rental_cal_pick(move |date_str: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        match ui.get_rental_cal_open() {
            1 => {
                ui.set_rental_pickup_date(date_str);
                if ui.get_rental_pickup_time().is_empty() {
                    ui.set_rental_pickup_time("08:00".into());
                }
            }
            2 => {
                ui.set_rental_expected_date(date_str);
                if ui.get_rental_expected_time().is_empty() {
                    ui.set_rental_expected_time("18:00".into());
                }
            }
            _ => {}
        }
        sync_rental_combined(&ui);
        ui.set_rental_cal_open(0);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_cal_today(move || {
        let Some(ui) = weak.upgrade() else { return };
        let today = c.borrow().now().date().format("%d/%m/%Y").to_string();
        match ui.get_rental_cal_open() {
            1 => {
                ui.set_rental_pickup_date(today.into());
                if ui.get_rental_pickup_time().is_empty() {
                    ui.set_rental_pickup_time("08:00".into());
                }
            }
            2 => {
                ui.set_rental_expected_date(today.into());
                if ui.get_rental_expected_time().is_empty() {
                    ui.set_rental_expected_time("18:00".into());
                }
            }
            _ => {}
        }
        sync_rental_combined(&ui);
        ui.set_rental_cal_open(0);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_search_rental_customers(move || {
        let Some(ui) = weak.upgrade() else { return };
        let query = ui.get_rental_customer_search();
        if !query.chars().any(|ch| ch.is_alphanumeric()) {
            ui.set_rental_customer_matches(model(Vec::new()));
            return;
        }
        let matches = c.borrow().search_order_customers(query.as_str());
        ui.set_rental_customer_matches(model(matches));
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_rental_customer(move |index: i32| {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_rental_customer_index(index);
        ui.set_rental_customer_picker_open(false);
        ui.set_rental_customer_search("".into());
        ui.set_rental_customer_matches(model(Vec::new()));
        if let Some((name, phone, _)) = c.borrow().customer_order_info(index) {
            ui.set_rental_customer_name(name.as_str().into());
            ui.set_rental_customer_phone(phone.as_str().into());
        } else {
            ui.set_rental_customer_name("".into());
            ui.set_rental_customer_phone("".into());
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_new_rental(move || {
        if let Some(ui) = weak.upgrade() {
            clear_rental_form(&ui);
            let now = c.borrow().now();
            if ui.get_rental_auto_now() {
                ui.set_rental_pickup_date(now.format("%d/%m/%Y").to_string().into());
                ui.set_rental_pickup_time(now.format("%H:%M").to_string().into());
            } else {
                ui.set_rental_pickup_date(now.format("%d/%m/%Y").to_string().into());
                ui.set_rental_pickup_time("08:00".into());
            }
            ui.set_rental_expected_date(now.format("%d/%m/%Y").to_string().into());
            ui.set_rental_expected_time("18:00".into());
            sync_rental_combined(&ui);
            ui.set_rental_customer_picker_open(true);
            ui.set_rental_tab(1);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_rental(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().load_rental(id.as_str());
        match outcome {
            Ok(view) => {
                ui.set_rental_id(id);
                set_rental_view(&ui, &view);
                ui.set_rental_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_draft_add(move || {
        let Some(ui) = weak.upgrade() else { return };
        let item_index = ui.get_rental_draft_item_index();
        let quantity = ui.get_rental_draft_quantity();
        let price = ui.get_rental_draft_price();
        let outcome = c
            .borrow_mut()
            .rental_draft_line(item_index, quantity.as_str(), price.as_str());
        match outcome {
            Ok(mut row) => {
                let mut rows: Vec<DraftLineRow> = ui.get_rental_draft().iter().collect();
                row.index = rows.len() as i32;
                rows.push(row);
                ui.set_rental_draft(model(rows));
                ui.set_rental_draft_price("".into());
                show_message(&ui, "Item incluído na locação.", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    ui.on_rental_draft_remove(move |index: i32| {
        if let Some(ui) = weak.upgrade() {
            let rows: Vec<DraftLineRow> = ui
                .get_rental_draft()
                .iter()
                .filter(|row| row.index != index)
                .collect();
            ui.set_rental_draft(model(reindex(rows)));
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_create(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = rental_form_from_ui(&ui);
        let lines: Vec<DraftLine> = ui
            .get_rental_draft()
            .iter()
            .map(|row| DraftLine {
                item_id: row.item_id.to_string(),
                quantity: row.quantity.to_string(),
                price: row.price.to_string(),
            })
            .collect();
        let outcome = c.borrow_mut().create_rental(form, &lines);
        if outcome.is_ok() {
            clear_rental_form(&ui);
            ui.set_rental_tab(0);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_pick_up(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_rental_id();
        let outcome = c.borrow_mut().rental_pick_up(id.as_str());
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_cancel(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_rental_id();
        let reason = ui.get_rental_cancel_reason();
        let outcome = c.borrow_mut().rental_cancel(id.as_str(), reason.as_str());
        if outcome.is_ok() {
            ui.set_rental_cancel_reason("".into());
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_register_return(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_rental_id();
        let line_index = ui.get_rental_return_line_index();
        let returned = ui.get_rental_return_returned();
        let damaged = ui.get_rental_return_damaged();
        let lost = ui.get_rental_return_lost();
        let notes = ui.get_rental_return_notes();
        let outcome = c.borrow_mut().rental_register_return(
            id.as_str(),
            line_index,
            returned.as_str(),
            damaged.as_str(),
            lost.as_str(),
            notes.as_str(),
        );
        if outcome.is_ok() {
            ui.set_rental_return_returned("0".into());
            ui.set_rental_return_damaged("0".into());
            ui.set_rental_return_lost("0".into());
            ui.set_rental_return_notes("".into());
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_return_all_good(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_rental_id();
        let outcome = c.borrow_mut().rental_return_all_good(id.as_str());
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_pay(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_rental_id();
        let method = ui.get_rental_pay_method_index();
        let account = ui.get_rental_pay_account_index();
        let amount = ui.get_rental_pay_amount();
        let notes = ui.get_rental_pay_notes();
        let outcome = c.borrow_mut().rental_pay_in_account(
            id.as_str(),
            method,
            amount.as_str(),
            notes.as_str(),
            account,
        );
        if outcome.is_ok() {
            ui.set_rental_pay_amount("".into());
            ui.set_rental_pay_account_index(0);
            ui.set_rental_pay_notes("".into());
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_rental_print_term(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_rental_id();
        if id.is_empty() {
            return;
        }
        match c.borrow_mut().print_rental_term(id.as_str()) {
            Ok(msg) => show_message(&ui, &msg, false),
            Err(error) => show_message(&ui, &error, true),
        }
    });
}

// ---------- Entregadores ----------

fn wire_deliverers(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_refresh_deliverers(move || {
        if let Some(ui) = weak.upgrade() {
            report(&ui, &c, Ok("Entregadores atualizados.".to_owned()));
        }
    });

    let weak = ui.as_weak();
    ui.on_new_deliverer(move || {
        if let Some(ui) = weak.upgrade() {
            clear_deliverer_form(&ui);
            ui.set_deliverer_active(true);
            ui.set_deliverer_tab(1);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_deliverer(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().load_deliverer(id.as_str());
        match outcome {
            Ok(form) => {
                fill_deliverer_form(&ui, &form);
                let is_active = ui
                    .get_deliverers()
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.status == "Ativo")
                    .unwrap_or(true);
                ui.set_deliverer_active(is_active);
                ui.set_deliverer_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_deliverer(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = deliverer_form_from_ui(&ui);
        let outcome = c.borrow_mut().save_deliverer(form);
        if outcome.is_ok() {
            clear_deliverer_form(&ui);
            ui.set_deliverer_tab(0);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_toggle_deliverer(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().toggle_deliverer(id.as_str());
        if outcome.is_ok() {
            ui.set_deliverer_active(!ui.get_deliverer_active());
        }
        report(&ui, &c, outcome);
    });
}

// ---------- Entregas ----------

fn wire_deliveries(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_search_deliveries(move || {
        if let Some(ui) = weak.upgrade() {
            report(&ui, &c, Ok("Lista atualizada.".to_owned()));
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_delivery_apply_day_preset(move |preset: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let day = c.borrow().delivery_day_preset(preset.as_str());
        ui.set_delivery_date(day.as_str().into());
        if ui.get_delivery_view_index() == 0 {
            ui.set_delivery_view_index(1);
        }
        refresh_or_report(&ui, &c);
    });

    let weak = ui.as_weak();
    ui.on_escape_pressed(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.get_message().is_empty() {
            show_message(&ui, "", false);
        }
        match ui.get_page().as_str() {
            "orders" => {
                if ui.get_order_quick_customer_open() {
                    ui.set_order_quick_customer_open(false);
                } else if ui.get_order_customer_picker_open() {
                    ui.set_order_customer_picker_open(false);
                } else if ui.get_order_tab() != 0 {
                    ui.set_order_tab(0);
                }
            }
            "products" => {
                if ui.get_product_tab() == 1 {
                    ui.set_product_tab(0);
                } else if ui.get_product_tab() == 2 && ui.get_category_tab() != 0 {
                    ui.set_category_tab(0);
                }
            }
            "stock" => ui.set_stock_tab(0),
            "customers" => ui.set_customer_tab(0),
            "sales" => ui.set_sale_tab(0),
            "payments" => ui.set_payment_tab(0),
            "rental-items" => ui.set_rental_item_tab(0),
            "rentals" => ui.set_rental_tab(0),
            "deliverers" => ui.set_deliverer_tab(0),
            "deliveries" => ui.set_delivery_tab(0),
            "cash-flow" => {
                if ui.get_cash_tab() == 3 && ui.get_cash_account_tab() != 0 {
                    ui.set_cash_account_tab(0);
                } else if ui.get_cash_tab() == 4 && ui.get_cash_category_tab() != 0 {
                    ui.set_cash_category_tab(0);
                }
            }
            _ => {}
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_delivery_apply_new_schedule_preset(move |preset: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let when = c.borrow().delivery_datetime_preset(preset.as_str());
        ui.set_delivery_new_schedule(when.as_str().into());
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_delivery_apply_schedule_preset(move |preset: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let when = c.borrow().delivery_datetime_preset(preset.as_str());
        ui.set_delivery_schedule_text(when.as_str().into());
    });

    let weak = ui.as_weak();
    ui.on_new_delivery(move || {
        if let Some(ui) = weak.upgrade() {
            clear_delivery_selection(&ui);
            clear_new_delivery_form(&ui);
            ui.set_delivery_tab(1);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_delivery(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().load_delivery(id.as_str());
        match outcome {
            Ok(view) => {
                ui.set_delivery_id(id);
                set_delivery_view(&ui, &view);
                ui.set_delivery_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_create_delivery(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = new_delivery_form_from_ui(&ui);
        let outcome = c.borrow_mut().create_delivery_and_open(form);
        match outcome {
            Ok((delivery_id, text)) => {
                clear_new_delivery_form(&ui);
                ui.set_delivery_id(delivery_id.as_str().into());
                report(&ui, &c, Ok(text));
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_schedule_delivery(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_delivery_id();
        let when = ui.get_delivery_schedule_text();
        let outcome = c.borrow_mut().schedule_delivery(id.as_str(), when.as_str());
        if outcome.is_ok() {
            ui.set_delivery_schedule_text("".into());
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_assign_delivery(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_delivery_id();
        let index = ui.get_delivery_deliverer_index();
        let outcome = c.borrow_mut().assign_delivery(id.as_str(), index);
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_depart_delivery(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_delivery_id();
        let outcome = c.borrow_mut().depart_delivery(id.as_str());
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_complete_delivery(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_delivery_id();
        let received = ui.get_delivery_received_by();
        let notes = ui.get_delivery_note();
        let outcome = c.borrow_mut().complete_delivery(
            id.as_str(),
            received.as_str(),
            notes.as_str(),
        );
        if outcome.is_ok() {
            ui.set_delivery_received_by("".into());
            ui.set_delivery_note("".into());
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_fail_delivery(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_delivery_id();
        let reason = ui.get_delivery_reason();
        let outcome = c.borrow_mut().fail_delivery(id.as_str(), reason.as_str());
        if outcome.is_ok() {
            ui.set_delivery_reason("".into());
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_cancel_delivery(move || {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_delivery_id();
        let reason = ui.get_delivery_reason();
        let outcome = c.borrow_mut().cancel_delivery(id.as_str(), reason.as_str());
        if outcome.is_ok() {
            ui.set_delivery_reason("".into());
        }
        report(&ui, &c, outcome);
    });
}

// ---------- Fluxo de caixa ----------

fn wire_cash_flow(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_switch_cash_tab(move |tab: i32| {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_cash_tab(tab);
        ui.set_cash_account_tab(0);
        ui.set_cash_category_tab(0);
        refresh_or_report(&ui, &c);
    });

    let weak = ui.as_weak();
    ui.on_escape_pressed(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.get_message().is_empty() {
            show_message(&ui, "", false);
        }
        match ui.get_page().as_str() {
            "orders" => {
                if ui.get_order_quick_customer_open() {
                    ui.set_order_quick_customer_open(false);
                } else if ui.get_order_customer_picker_open() {
                    ui.set_order_customer_picker_open(false);
                } else if ui.get_order_tab() != 0 {
                    ui.set_order_tab(0);
                }
            }
            "products" => {
                if ui.get_product_tab() == 1 {
                    ui.set_product_tab(0);
                } else if ui.get_product_tab() == 2 && ui.get_category_tab() != 0 {
                    ui.set_category_tab(0);
                }
            }
            "stock" => ui.set_stock_tab(0),
            "customers" => ui.set_customer_tab(0),
            "sales" => ui.set_sale_tab(0),
            "payments" => ui.set_payment_tab(0),
            "rental-items" => ui.set_rental_item_tab(0),
            "rentals" => ui.set_rental_tab(0),
            "deliverers" => ui.set_deliverer_tab(0),
            "deliveries" => ui.set_delivery_tab(0),
            "cash-flow" => {
                if ui.get_cash_tab() == 3 && ui.get_cash_account_tab() != 0 {
                    ui.set_cash_account_tab(0);
                } else if ui.get_cash_tab() == 4 && ui.get_cash_category_tab() != 0 {
                    ui.set_cash_category_tab(0);
                }
            }
            _ => {}
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_cash_apply_period_preset(move |preset: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let (from, to) = c.borrow().period_preset(preset.as_str());
        ui.set_cash_filter_from(from.as_str().into());
        ui.set_cash_filter_to(to.as_str().into());
        refresh_or_report(&ui, &c);
    });

    let weak = ui.as_weak();
    ui.on_escape_pressed(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.get_message().is_empty() {
            show_message(&ui, "", false);
        }
        match ui.get_page().as_str() {
            "orders" => {
                if ui.get_order_quick_customer_open() {
                    ui.set_order_quick_customer_open(false);
                } else if ui.get_order_customer_picker_open() {
                    ui.set_order_customer_picker_open(false);
                } else if ui.get_order_tab() != 0 {
                    ui.set_order_tab(0);
                }
            }
            "products" => {
                if ui.get_product_tab() == 1 {
                    ui.set_product_tab(0);
                } else if ui.get_product_tab() == 2 && ui.get_category_tab() != 0 {
                    ui.set_category_tab(0);
                }
            }
            "stock" => ui.set_stock_tab(0),
            "customers" => ui.set_customer_tab(0),
            "sales" => ui.set_sale_tab(0),
            "payments" => ui.set_payment_tab(0),
            "rental-items" => ui.set_rental_item_tab(0),
            "rentals" => ui.set_rental_tab(0),
            "deliverers" => ui.set_deliverer_tab(0),
            "deliveries" => ui.set_delivery_tab(0),
            "cash-flow" => {
                if ui.get_cash_tab() == 3 && ui.get_cash_account_tab() != 0 {
                    ui.set_cash_account_tab(0);
                } else if ui.get_cash_tab() == 4 && ui.get_cash_category_tab() != 0 {
                    ui.set_cash_category_tab(0);
                }
            }
            _ => {}
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_refresh_cash_flow(move || {
        if let Some(ui) = weak.upgrade() {
            report(&ui, &c, Ok("Fluxo de caixa atualizado.".to_owned()));
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_export_cash_flow(move || {
        let Some(ui) = weak.upgrade() else { return };
        let filter = cash_filter_from_ui(&ui);
        let outcome = c.borrow_mut().export_cash_movements(&filter);
        match outcome {
            Ok(text) => show_message(&ui, &text, false),
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_cash_movement_kind_changed(move || {
        let Some(ui) = weak.upgrade() else { return };
        let kind = ui.get_cash_new_kind_index();
        match c.borrow_mut().cash_category_options(kind) {
            Ok(options) => {
                ui.set_cash_movement_category_options(model(options));
                ui.set_cash_new_category_index(0);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_record_cash_movement(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = new_cash_movement_form_from_ui(&ui);
        let outcome = c.borrow_mut().record_cash_movement(form);
        if outcome.is_ok() {
            ui.set_cash_new_amount("".into());
            ui.set_cash_new_occurred("".into());
            ui.set_cash_new_description("".into());
            ui.set_cash_tab(0);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    ui.on_new_cash_account(move || {
        if let Some(ui) = weak.upgrade() {
            clear_cash_account_form(&ui);
            ui.set_cash_account_active(true);
            ui.set_cash_account_tab(1);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_cash_account(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        match c.borrow_mut().load_cash_account(id.as_str()) {
            Ok(form) => {
                fill_cash_account_form(&ui, &form);
                let is_active = ui
                    .get_cash_accounts()
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.status == "Ativo")
                    .unwrap_or(true);
                ui.set_cash_account_active(is_active);
                ui.set_cash_account_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_cash_account(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = cash_account_form_from_ui(&ui);
        let outcome = c.borrow_mut().save_cash_account(form);
        if outcome.is_ok() {
            clear_cash_account_form(&ui);
            ui.set_cash_account_tab(0);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_toggle_cash_account(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().toggle_cash_account(id.as_str());
        if outcome.is_ok() {
            ui.set_cash_account_active(!ui.get_cash_account_active());
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    ui.on_new_cash_category(move || {
        if let Some(ui) = weak.upgrade() {
            clear_cash_category_form(&ui);
            ui.set_cash_category_active(true);
            ui.set_cash_category_tab(1);
            show_message(&ui, "", false);
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_select_cash_category(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        match c.borrow_mut().load_cash_category(id.as_str()) {
            Ok(form) => {
                fill_cash_category_form(&ui, &form);
                let is_active = ui
                    .get_cash_categories()
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.status == "Ativo")
                    .unwrap_or(true);
                ui.set_cash_category_active(is_active);
                ui.set_cash_category_tab(1);
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_cash_category(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = cash_category_form_from_ui(&ui);
        let outcome = c.borrow_mut().save_cash_category(form);
        if outcome.is_ok() {
            clear_cash_category_form(&ui);
            ui.set_cash_category_tab(0);
        }
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_toggle_cash_category(move |id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().toggle_cash_category(id.as_str());
        if outcome.is_ok() {
            ui.set_cash_category_active(!ui.get_cash_category_active());
        }
        report(&ui, &c, outcome);
    });
}

// ---------- Relatórios ----------

fn wire_reports(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_report_apply_period_preset(move |preset: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let (from, to) = c.borrow().period_preset(preset.as_str());
        ui.set_report_from(from.as_str().into());
        ui.set_report_to(to.as_str().into());
        let kind = ui.get_report_kind_index();
        let outcome = c.borrow_mut().report_table(kind, from.as_str(), to.as_str());
        match outcome {
            Ok(table) => {
                apply_table(&ui, &table);
                show_message(&ui, "Relatório gerado.", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_generate_report(move || {
        let Some(ui) = weak.upgrade() else { return };
        let kind = ui.get_report_kind_index();
        let from = ui.get_report_from();
        let to = ui.get_report_to();
        let outcome = c.borrow_mut().report_table(kind, from.as_str(), to.as_str());
        match outcome {
            Ok(table) => {
                apply_table(&ui, &table);
                show_message(&ui, "Relatório gerado.", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_export_report(move || {
        let Some(ui) = weak.upgrade() else { return };
        let kind = ui.get_report_kind_index();
        let from = ui.get_report_from();
        let to = ui.get_report_to();
        let outcome = c.borrow_mut().export_report(kind, from.as_str(), to.as_str());
        report(&ui, &c, outcome);
    });
}

// ---------- Configurações ----------

fn wire_settings(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_create_backup(move || {
        let Some(ui) = weak.upgrade() else { return };
        let outcome = c.borrow_mut().create_backup();
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_prepare_restore(move || {
        let Some(ui) = weak.upgrade() else { return };
        let index = ui.get_settings_backup_index();
        let confirmed = ui.get_settings_restore_confirmed();
        let outcome = c.borrow_mut().prepare_restore(index, confirmed);
        if outcome.is_ok() {
            ui.set_settings_restore_confirmed(false);
        }
        report(&ui, &c, outcome);
    });
}

// ---------- Emitente ----------

fn wire_issuer(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_load_issuer(move || {
        let Some(ui) = weak.upgrade() else { return };
        match c.borrow_mut().load_issuer_form() {
            Ok(form) => {
                set_issuer_form(&ui, &form);
                show_message(&ui, "Dados do emitente carregados.", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_save_issuer(move || {
        let Some(ui) = weak.upgrade() else { return };
        let form = issuer_form_from_ui(&ui);
        let outcome = c.borrow_mut().save_issuer(form);
        report(&ui, &c, outcome);
    });

    let weak = ui.as_weak();
    ui.on_pick_issuer_logo(move || {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Selecionar logo do emitente")
            .add_filter("Imagens", &["png", "jpg", "jpeg", "webp", "gif", "svg"])
            .pick_file()
        {
            ui.set_issuer_logo_path(path.to_string_lossy().as_ref().into());
        }
    });

    let weak = ui.as_weak();
    ui.on_pick_issuer_certificate(move || {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Selecionar certificado digital A1")
            .add_filter("Certificado Digital", &["pfx", "p12"])
            .pick_file()
        {
            ui.set_issuer_certificate_path(path.to_string_lossy().as_ref().into());
        }
    });
}

fn issuer_form_from_ui(ui: &MainWindow) -> crate::presentation::controller::issuer::IssuerForm {
    crate::presentation::controller::issuer::IssuerForm {
        person_type_index: ui.get_issuer_person_type_index(),
        legal_name: ui.get_issuer_legal_name().into(),
        trade_name: ui.get_issuer_trade_name().into(),
        document: ui.get_issuer_document().into(),
        state_registration: ui.get_issuer_ie().into(),
        municipal_registration: ui.get_issuer_im().into(),
        street: ui.get_issuer_street().into(),
        complement: ui.get_issuer_complement().into(),
        neighborhood: ui.get_issuer_neighborhood().into(),
        city: ui.get_issuer_city().into(),
        state: ui.get_issuer_state().into(),
        postal_code: ui.get_issuer_postal_code().into(),
        phone: ui.get_issuer_phone().into(),
        whatsapp: ui.get_issuer_whatsapp().into(),
        email: ui.get_issuer_email().into(),
        website: ui.get_issuer_website().into(),
        logo_path: ui.get_issuer_logo_path().into(),
        contact_person: ui.get_issuer_contact_person().into(),
        notes: ui.get_issuer_notes().into(),
        tax_regime_index: ui.get_issuer_tax_regime_index(),
        main_cnae: ui.get_issuer_main_cnae().into(),
        certificate_path: ui.get_issuer_certificate_path().into(),
        nfce_csc_id: ui.get_issuer_nfce_csc_id().into(),
        nfce_csc: ui.get_issuer_nfce_csc().into(),
    }
}

fn set_issuer_form(ui: &MainWindow, form: &crate::presentation::controller::issuer::IssuerForm) {
    ui.set_issuer_person_type_index(form.person_type_index);
    ui.set_issuer_legal_name(form.legal_name.as_str().into());
    ui.set_issuer_trade_name(form.trade_name.as_str().into());
    ui.set_issuer_document(form.document.as_str().into());
    ui.set_issuer_ie(form.state_registration.as_str().into());
    ui.set_issuer_im(form.municipal_registration.as_str().into());
    ui.set_issuer_street(form.street.as_str().into());
    ui.set_issuer_complement(form.complement.as_str().into());
    ui.set_issuer_neighborhood(form.neighborhood.as_str().into());
    ui.set_issuer_city(form.city.as_str().into());
    ui.set_issuer_state(form.state.as_str().into());
    ui.set_issuer_postal_code(form.postal_code.as_str().into());
    ui.set_issuer_phone(form.phone.as_str().into());
    ui.set_issuer_whatsapp(form.whatsapp.as_str().into());
    ui.set_issuer_email(form.email.as_str().into());
    ui.set_issuer_website(form.website.as_str().into());
    ui.set_issuer_logo_path(form.logo_path.as_str().into());
    ui.set_issuer_contact_person(form.contact_person.as_str().into());
    ui.set_issuer_notes(form.notes.as_str().into());
    ui.set_issuer_tax_regime_index(form.tax_regime_index);
    ui.set_issuer_main_cnae(form.main_cnae.as_str().into());
    ui.set_issuer_certificate_path(form.certificate_path.as_str().into());
    ui.set_issuer_nfce_csc_id(form.nfce_csc_id.as_str().into());
    ui.set_issuer_nfce_csc(form.nfce_csc.as_str().into());
}

// ---------- Atualização e mensagens ----------

fn stock_action(ui: &MainWindow, controller: &RefCell<Controller>, action: StockAction) {
    let selected = ui.get_stock_selected_id();
    let amount = ui.get_stock_amount();
    let reason = ui.get_stock_reason();
    let outcome = controller.borrow_mut().stock_operation(
        selected.as_str(),
        action,
        amount.as_str(),
        reason.as_str(),
    );
    if outcome.is_ok() {
        ui.set_stock_amount("".into());
        ui.set_stock_reason("".into());
        ui.set_confirm_stock_adjust(false);
    }
    report(ui, controller, outcome);
}

/// Recarrega apenas os dados da tela ativa a partir do controlador.
/// Campos de formulário em edição não são sobrescritos: só listas e estados derivados.
fn refresh_page(ui: &MainWindow, controller: &RefCell<Controller>) -> Result<(), String> {
    let mut c = controller.borrow_mut();
    let page = ui.get_page();

    match page.as_str() {
        "pdv" => {
            let search = ui.get_pdv_product_search();
            let cat_idx = ui.get_pdv_category_index();
            ui.set_pdv_category_options(model(c.pdv_category_options()?));
            ui.set_pdv_products(model(c.pdv_product_rows_filtered(search.as_str(), cat_idx)?));
            ui.set_pdv_account_options(model(c.payment_account_options()?));
        }
        "dashboard" => {
            ui.set_dash_cards(model(c.dashboard()?));
            let overview = c.dashboard_overview(
                ui.get_dash_scope_index(),
                ui.get_dash_period_index(),
                ui.get_dash_sales_chart_period(),
                ui.get_dash_rentals_chart_period(),
            )?;
            ui.set_dash_updated_at(overview.updated_at.into());
            ui.set_dash_period_options(model(
                overview
                    .period_options
                    .into_iter()
                    .map(SharedString::from)
                    .collect(),
            ));
            ui.set_dash_sold_label(overview.sold_label.into());
            ui.set_dash_sold_value(overview.sold_value.into());
            ui.set_dash_sold_badge(overview.sold_badge.into());
            ui.set_dash_received_label(overview.received_label.into());
            ui.set_dash_received_value(overview.received_value.into());
            ui.set_dash_received_badge(overview.received_badge.into());
            ui.set_dash_received_badge_positive(overview.received_badge_positive);
            ui.set_dash_receivable_value(overview.receivable_value.into());
            ui.set_dash_receivable_subtitle(overview.receivable_subtitle.into());
            ui.set_dash_active_rentals_value(overview.active_rentals_value.into());
            ui.set_dash_active_rentals_subtitle(overview.active_rentals_subtitle.into());

            ui.set_dash_sales_chart_title(overview.sales_chart.title.into());
            ui.set_dash_sales_chart_line(overview.sales_chart.line_path.into());
            ui.set_dash_sales_chart_area(overview.sales_chart.area_path.into());
            ui.set_dash_sales_chart_y3(overview.sales_chart.y_label_3.into());
            ui.set_dash_sales_chart_y2(overview.sales_chart.y_label_2.into());
            ui.set_dash_sales_chart_y1(overview.sales_chart.y_label_1.into());
            ui.set_dash_sales_chart_points(model(overview.sales_chart.points));

            ui.set_dash_rentals_chart_title(overview.rentals_chart.title.into());
            ui.set_dash_rentals_chart_line(overview.rentals_chart.line_path.into());
            ui.set_dash_rentals_chart_area(overview.rentals_chart.area_path.into());
            ui.set_dash_rentals_chart_y3(overview.rentals_chart.y_label_3.into());
            ui.set_dash_rentals_chart_y2(overview.rentals_chart.y_label_2.into());
            ui.set_dash_rentals_chart_y1(overview.rentals_chart.y_label_1.into());
            ui.set_dash_rentals_chart_points(model(overview.rentals_chart.points));

            ui.set_dash_total_alerts_count(overview.total_alerts_count);
            ui.set_dash_total_alerts_label(overview.total_alerts_label.into());
            ui.set_dash_alerts(model(overview.alerts));
            ui.set_dash_critical_products_count(overview.critical_products_count.into());
            ui.set_dash_pending_deliveries_count(overview.pending_deliveries_count.into());
            ui.set_dash_awaiting_delivery_count(overview.awaiting_delivery_count.into());
            ui.set_dash_awaiting_delivery_label(overview.awaiting_delivery_label.into());
        }
        "products" => {
            c.load_categories()?;
            ui.set_category_options(model(c.category_options()));
            ui.set_categories(model(c.category_rows()));

            let search = ui.get_product_search();
            ui.set_products(model(c.product_rows(search.as_str())?));

            let product_id = ui.get_product_id();
            if !product_id.is_empty() {
                ui.set_product_stock(c.product_stock(product_id.as_str())?.into());
            }
        }
        "categories" => {
            c.load_categories()?;
            ui.set_category_options(model(c.category_options()));
            ui.set_categories(model(c.category_rows()));
        }
        "stock" => {
            c.load_categories()?;
            let search = ui.get_stock_search();
            let only_low = ui.get_stock_only_low();
            ui.set_stock_items(model(c.stock_items_filtered(search.as_str(), only_low)?));
            ui.set_stock_alert(c.stock_alert_text()?.into());

            let selected = ui.get_stock_selected_id();
            if !selected.is_empty() {
                ui.set_stock_selected_current(c.product_stock_value(selected.as_str())? as i32);
                ui.set_movements(model(c.stock_movements(selected.as_str())?));
            }
        }
        "customers" => {
            let customer_search = ui.get_customer_search();
            ui.set_customers(model(c.customer_rows(customer_search.as_str())?));
        }
        "orders" => {
            c.load_lookups()?;
            ui.set_customer_options(model(c.customer_options()));
            ui.set_product_options(model(c.product_options()));
            let customer_query = ui.get_order_customer_search();
            let customer_matches = if customer_query.chars().any(|ch| ch.is_alphanumeric()) {
                c.search_order_customers(customer_query.as_str())
            } else {
                Vec::new()
            };
            ui.set_order_customer_matches(model(customer_matches));
            let search = ui.get_order_search();
            let status = ui.get_order_status_filter();
            ui.set_orders(model(c.order_rows_filtered(search.as_str(), status)?));

            let order_id = ui.get_order_id();
            if !order_id.is_empty() {
                let view = c.load_order(order_id.as_str())?;
                set_order_state(ui, &view);
            }
        }
        "sales" => {
            let search = ui.get_sale_search();
            let status = ui.get_sale_status_filter();
            ui.set_sales(model(c.sale_rows_filtered(search.as_str(), status)?));

            let sale_id = ui.get_sale_id();
            if !sale_id.is_empty() {
                let view = c.load_sale(sale_id.as_str())?;
                set_sale_state(ui, &view);
            }
        }
        "payments" => {
            ui.set_payment_account_options(model(c.payment_account_options()?));
            ui.set_balances(model(c.balance_rows()?));
            ui.set_rental_balances(model(c.rental_balance_rows()?));

            let pay_id = ui.get_pay_sale_id();
            if !pay_id.is_empty() {
                let view = if ui.get_pay_source_tab() == 1 {
                    c.load_rental_payment_view(pay_id.as_str())?
                } else {
                    c.load_payment_view(pay_id.as_str())?
                };
                set_pay_state(ui, &view);
            }
        }
        "rental-items" => {
            ui.set_rental_items(model(c.rental_item_rows()?));
        }
        "rentals" => {
            c.load_lookups()?;
            ui.set_customer_options(model(c.customer_options()));
            ui.set_rental_item_options(model(c.rental_item_options()?));
            ui.set_payment_account_options(model(c.payment_account_options()?));
            let search = ui.get_rental_search();
            let status = ui.get_rental_status_filter();
            ui.set_rentals(model(c.rental_rows_filtered(search.as_str(), status)?));

            let rental_id = ui.get_rental_id();
            if !rental_id.is_empty() {
                let view = c.load_rental(rental_id.as_str())?;
                set_rental_view(ui, &view);
            }
        }
        "cash-flow" => {
            ui.set_cash_account_filter_options(model(c.cash_account_filter_options()?));
            ui.set_cash_category_filter_options(model(c.cash_category_filter_options()?));
            let active_accounts = c.cash_account_options()?;
            if ui.get_cash_new_to_account_index() as usize >= active_accounts.len() {
                ui.set_cash_new_to_account_index(if active_accounts.len() > 1 { 1 } else { 0 });
            }
            ui.set_cash_account_options(model(active_accounts));
            let kind = ui.get_cash_new_kind_index();
            ui.set_cash_movement_category_options(model(c.cash_category_options(kind)?));

            let filter = cash_filter_from_ui(ui);
            let dash = c.cash_flow_dashboard(
                &filter.from,
                &filter.to,
                ui.get_cash_granularity_index(),
            )?;
            ui.set_cash_cards(model(dash.cards));
            ui.set_cash_account_cards(model(dash.account_cards));
            ui.set_cash_buckets(model(dash.buckets));
            ui.set_cash_projected_text(dash.projected_text.as_str().into());
            ui.set_cash_movements(model(c.cash_movement_rows(&filter)?));
            ui.set_cash_accounts(model(c.cash_account_rows()?));
            ui.set_cash_categories(model(c.cash_category_rows()?));
        }
        "cash-accounts" => {
            ui.set_cash_accounts(model(c.cash_account_rows()?));
        }
        "cash-categories" => {
            ui.set_cash_categories(model(c.cash_category_rows()?));
        }
        "deliverers" => {
            ui.set_deliverers(model(c.deliverer_rows()?));
        }
        "deliveries" => {
            c.load_lookups()?;
            ui.set_deliverer_options(model(c.deliverer_options()?));
            ui.set_delivery_order_options(model(c.delivery_order_options()?));
            ui.set_delivery_panel(model(c.delivery_panel_cards()?));

            let view_index = ui.get_delivery_view_index();
            let date = ui.get_delivery_date();
            ui.set_deliveries(model(c.delivery_rows(view_index, date.as_str())?));

            let delivery_id = ui.get_delivery_id();
            if !delivery_id.is_empty() {
                let view = c.load_delivery(delivery_id.as_str())?;
                set_delivery_view(ui, &view);
            }
        }
        "reports" => {
            ui.set_report_kind_options(model(report_kind_options()));
        }
        "issuer" => {
            let form = c.load_issuer_form()?;
            set_issuer_form(ui, &form);
        }
        "settings" => {
            let settings = c.settings_view()?;
            ui.set_settings_data_folder(settings.data_folder.as_str().into());
            ui.set_settings_database_file(settings.database_file.as_str().into());
            ui.set_settings_backups_folder(settings.backups_folder.as_str().into());
            ui.set_settings_exports_folder(settings.exports_folder.as_str().into());
            ui.set_settings_schema_version(settings.schema_version.as_str().into());
            ui.set_settings_backups(model(settings.backup_options));
        }
        _ => {}
    }

    Ok(())
}

fn refresh_or_report(ui: &MainWindow, controller: &RefCell<Controller>) {
    match refresh_page(ui, controller) {
        Ok(()) => show_message(ui, "", false),
        Err(error) => show_message(ui, &error, true),
    }
}

/// Exibe o resultado de uma ação e, se ela deu certo, recarrega os dados da tela ativa.
fn report(ui: &MainWindow, controller: &RefCell<Controller>, outcome: Result<String, String>) {
    match outcome {
        Ok(text) => match refresh_page(ui, controller) {
            Ok(()) => show_message(ui, &text, false),
            Err(error) => show_message(ui, &error, true),
        },
        Err(error) => show_message(ui, &error, true),
    }
}

fn show_message(ui: &MainWindow, text: &str, is_error: bool) {
    thread_local! {
        static AUTO_DISMISS: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
    }

    ui.set_message(text.into());
    ui.set_message_is_error(is_error);

    AUTO_DISMISS.with(|slot| {
        *slot.borrow_mut() = None;
        if !is_error && !text.is_empty() {
            let weak = ui.as_weak();
            let expected = text.to_owned();
            let timer = slint::Timer::default();
            timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(4500),
                move || {
                    if let Some(ui) = weak.upgrade() {
                        if !ui.get_message_is_error() && ui.get_message().as_str() == expected {
                            ui.set_message("".into());
                        }
                    }
                },
            );
            *slot.borrow_mut() = Some(timer);
        }
    });
}

fn reset_tabs(ui: &MainWindow) {
    ui.set_product_tab(0);
    ui.set_category_tab(0);
    ui.set_stock_tab(0);
    ui.set_customer_tab(0);
    ui.set_order_tab(0);
    ui.set_sale_tab(0);
    ui.set_payment_tab(0);
    ui.set_rental_item_tab(0);
    ui.set_rental_tab(0);
    ui.set_deliverer_tab(0);
    ui.set_delivery_tab(0);
    ui.set_cash_tab(0);
    ui.set_cash_account_tab(0);
    ui.set_cash_category_tab(0);
}

fn reset_confirmations(ui: &MainWindow) {
    ui.set_confirm_stock_adjust(false);
    ui.set_confirm_cancel_order(false);
    ui.set_confirm_cancel_sale(false);
    ui.set_confirm_writeoff_rental_item(false);
    ui.set_confirm_cancel_rental(false);
    ui.set_confirm_fail_delivery(false);
    ui.set_confirm_cancel_delivery(false);
}

fn page_for(key: &str) -> &'static str {
    match key {
        "dashboard" => "dashboard",
        "pdv" => "pdv",
        "products" => "products",
        "categories" => "categories",
        "stock" => "stock",
        "customers" => "customers",
        "orders" => "orders",
        "sales" => "sales",
        "payments" => "payments",
        "cash-flow" => "cash-flow",
        "cash-accounts" => "cash-accounts",
        "cash-categories" => "cash-categories",
        "rental-items" => "rental-items",
        "rentals" => "rentals",
        "deliverers" => "deliverers",
        "deliveries" => "deliveries",
        "reports" => "reports",
        "issuer" => "issuer",
        "settings" => "settings",
        _ => "pending",
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// Renumera as linhas do rascunho após uma remoção.
fn reindex(mut rows: Vec<DraftLineRow>) -> Vec<DraftLineRow> {
    for (position, row) in rows.iter_mut().enumerate() {
        row.index = position as i32;
    }
    rows
}

fn apply_table(ui: &MainWindow, table: &ReportTable) {
    ui.set_report_title(table.title.as_str().into());
    ui.set_report_summary(table.summary.as_str().into());
    ui.set_report_header(model(vec![report_row(&table.headers)]));
    ui.set_report_rows(model(table.rows.iter().map(|row| report_row(row)).collect()));
}

// ---------- Produtos e categorias ----------

fn product_form_from_ui(ui: &MainWindow) -> ProductForm {
    ProductForm {
        id: ui.get_product_id().to_string(),
        sku: ui.get_product_sku().to_string(),
        name: ui.get_product_name().to_string(),
        description: ui.get_product_description().to_string(),
        purchase: ui.get_product_purchase().to_string(),
        sale: ui.get_product_sale().to_string(),
        min_stock: ui.get_product_min_stock().to_string(),
        unit: ui.get_product_unit().to_string(),
        category_index: ui.get_product_category_index(),
        initial_stock: ui.get_product_initial_stock().to_string(),
    }
}

fn fill_product_form(ui: &MainWindow, form: &ProductForm) {
    ui.set_product_id(form.id.as_str().into());
    ui.set_product_sku(form.sku.as_str().into());
    ui.set_product_name(form.name.as_str().into());
    ui.set_product_description(form.description.as_str().into());
    ui.set_product_purchase(form.purchase.as_str().into());
    ui.set_product_sale(form.sale.as_str().into());
    ui.set_product_min_stock(form.min_stock.as_str().into());
    ui.set_product_unit(form.unit.as_str().into());
    ui.set_product_category_index(form.category_index);
    ui.set_product_initial_stock(form.initial_stock.as_str().into());
}

fn clear_product_form(ui: &MainWindow) {
    fill_product_form(
        ui,
        &ProductForm {
            min_stock: "0".to_owned(),
            unit: "un".to_owned(),
            initial_stock: "0".to_owned(),
            ..ProductForm::default()
        },
    );
    ui.set_product_stock("".into());
}

fn clear_category_form(ui: &MainWindow) {
    ui.set_category_id("".into());
    ui.set_category_name("".into());
}

// ---------- Clientes ----------

fn customer_form_from_ui(ui: &MainWindow) -> CustomerForm {
    CustomerForm {
        id: ui.get_customer_id().to_string(),
        name: ui.get_customer_name().to_string(),
        person_index: ui.get_customer_person_index(),
        document: ui.get_customer_document().to_string(),
        phone: ui.get_customer_phone().to_string(),
        whatsapp: ui.get_customer_whatsapp().to_string(),
        street: compose_street(
            ui.get_customer_street().as_str(),
            ui.get_customer_number().as_str(),
            ui.get_customer_complement().as_str(),
        ),
        neighborhood: ui.get_customer_neighborhood().to_string(),
        city: ui.get_customer_city().to_string(),
        notes: ui.get_customer_notes().to_string(),
    }
}

fn fill_customer_form(ui: &MainWindow, form: &CustomerForm) {
    let (street, number, complement) = split_street_parts(&form.street);
    ui.set_customer_id(form.id.as_str().into());
    ui.set_customer_name(form.name.as_str().into());
    ui.set_customer_person_index(form.person_index);
    ui.set_customer_document(form.document.as_str().into());
    ui.set_customer_phone(form.phone.as_str().into());
    ui.set_customer_whatsapp(form.whatsapp.as_str().into());
    ui.set_customer_street(street.as_str().into());
    ui.set_customer_number(number.as_str().into());
    ui.set_customer_complement(complement.as_str().into());
    ui.set_customer_neighborhood(form.neighborhood.as_str().into());
    ui.set_customer_city(form.city.as_str().into());
    ui.set_customer_notes(form.notes.as_str().into());
}

fn clear_customer_form(ui: &MainWindow) {
    fill_customer_form(ui, &CustomerForm::default());
}

// ---------- Pedidos ----------

fn order_form_from_ui(ui: &MainWindow) -> OrderForm {
    let street = compose_street(
        ui.get_order_street().as_str(),
        ui.get_order_number().as_str(),
        ui.get_order_complement().as_str(),
    );
    OrderForm {
        id: ui.get_order_id().to_string(),
        customer_index: ui.get_order_customer_index(),
        origin_index: ui.get_order_origin_index(),
        mode_index: ui.get_order_mode_index(),
        street,
        neighborhood: ui.get_order_neighborhood().to_string(),
        city: ui.get_order_city().to_string(),
        discount: ui.get_order_discount().to_string(),
        notes: ui.get_order_notes().to_string(),
    }
}

fn fill_order_form(ui: &MainWindow, form: &OrderForm) {
    let (street, number, complement) = split_street_parts(&form.street);
    ui.set_order_id(form.id.as_str().into());
    ui.set_order_customer_index(form.customer_index);
    ui.set_order_origin_index(form.origin_index);
    ui.set_order_mode_index(form.mode_index);
    ui.set_order_street(street.as_str().into());
    ui.set_order_number(number.as_str().into());
    ui.set_order_complement(complement.as_str().into());
    ui.set_order_neighborhood(form.neighborhood.as_str().into());
    ui.set_order_city(form.city.as_str().into());
    ui.set_order_discount(form.discount.as_str().into());
    ui.set_order_notes(form.notes.as_str().into());
    clear_order_errors(ui);
}

fn sync_order_customer_display(ui: &MainWindow, controller: &Controller, customer_index: i32) {
    if let Some((name, phone, address)) = controller.customer_order_info(customer_index) {
        ui.set_order_customer_name(name.as_str().into());
        ui.set_order_customer_phone(phone.as_str().into());
        ui.set_order_customer_has_address(address.is_some());
    } else {
        ui.set_order_customer_name("".into());
        ui.set_order_customer_phone("".into());
        ui.set_order_customer_has_address(false);
    }
}

fn apply_selected_order_customer(
    ui: &MainWindow,
    controller: &Controller,
    customer_index: i32,
    overwrite_address: bool,
) {
    ui.set_order_customer_index(customer_index);
    ui.set_order_customer_picker_open(false);
    ui.set_order_customer_search("".into());
    ui.set_order_customer_matches(model(Vec::new()));
    ui.set_order_error_customer("".into());

    if let Some((name, phone, address)) = controller.customer_order_info(customer_index) {
        ui.set_order_customer_name(name.as_str().into());
        ui.set_order_customer_phone(phone.as_str().into());
        ui.set_order_customer_has_address(address.is_some());
        if overwrite_address {
            if let Some(addr) = address {
                ui.set_order_street(addr.street.as_str().into());
                ui.set_order_number(addr.number.as_str().into());
                ui.set_order_complement(addr.complement.as_str().into());
                ui.set_order_neighborhood(addr.neighborhood.as_str().into());
                ui.set_order_city(addr.city.as_str().into());
            } else {
                ui.set_order_street("".into());
                ui.set_order_number("".into());
                ui.set_order_complement("".into());
                ui.set_order_neighborhood("".into());
                ui.set_order_city("".into());
            }
            ui.set_order_error_street("".into());
            ui.set_order_error_neighborhood("".into());
            ui.set_order_error_city("".into());
        }
    }
}

fn validate_order_header(ui: &MainWindow) -> bool {
    clear_order_errors(ui);
    let mut valid = true;

    if ui.get_order_id().is_empty() && ui.get_order_customer_index() < 0 {
        ui.set_order_error_customer("Selecione um cliente para continuar.".into());
        valid = false;
    }

    if ui.get_order_mode_index() == 0 {
        if ui.get_order_street().trim().is_empty() {
            ui.set_order_error_street("Informe o logradouro.".into());
            valid = false;
        }
        if ui.get_order_neighborhood().trim().is_empty() {
            ui.set_order_error_neighborhood("Informe o bairro.".into());
            valid = false;
        }
        if ui.get_order_city().trim().is_empty() {
            ui.set_order_error_city("Informe a cidade.".into());
            valid = false;
        }
    }

    valid
}

fn clear_order_errors(ui: &MainWindow) {
    ui.set_order_error_customer("".into());
    ui.set_order_error_street("".into());
    ui.set_order_error_neighborhood("".into());
    ui.set_order_error_city("".into());
}

fn clear_quick_customer_form(ui: &MainWindow) {
    ui.set_quick_customer_name("".into());
    ui.set_quick_customer_phone("".into());
    ui.set_quick_customer_street("".into());
    ui.set_quick_customer_neighborhood("".into());
    ui.set_quick_customer_city("".into());
    ui.set_quick_customer_error("".into());
}

/// Atualiza somente o estado derivado do pedido (itens, totais, situação e edição).
fn set_order_state(ui: &MainWindow, view: &OrderView) {
    ui.set_order_status(view.status.as_str().into());
    ui.set_order_totals(view.totals.as_str().into());
    ui.set_order_items(model(view.items.clone()));
    ui.set_order_editable(view.editable);
    ui.set_confirm_cancel_order(false);
}

fn clear_order_form(ui: &MainWindow) {
    fill_order_form(
        ui,
        &OrderForm {
            customer_index: -1,
            discount: "0,00".to_owned(),
            ..OrderForm::default()
        },
    );
    ui.set_order_step(0);
    ui.set_order_customer_name("".into());
    ui.set_order_customer_phone("".into());
    ui.set_order_customer_search("".into());
    ui.set_order_customer_matches(model(Vec::new()));
    ui.set_order_customer_picker_open(false);
    ui.set_order_customer_has_address(false);
    ui.set_order_quick_customer_open(false);
    clear_quick_customer_form(ui);
    ui.set_order_status("Novo pedido".into());
    ui.set_order_totals("".into());
    ui.set_order_items(model(Vec::new()));
    ui.set_order_editable(true);
    clear_item_form(ui);
}

fn item_form_from_ui(ui: &MainWindow) -> ItemForm {
    ItemForm {
        product_index: ui.get_order_item_product_index(),
        quantity: ui.get_order_item_quantity().to_string(),
        unit_price: ui.get_order_item_price().to_string(),
        discount: ui.get_order_item_discount().to_string(),
    }
}

fn clear_item_form(ui: &MainWindow) {
    ui.set_order_item_product_index(-1);
    ui.set_order_item_quantity("1".into());
    ui.set_order_item_price("".into());
    ui.set_order_item_discount("0,00".into());
}

// ---------- Vendas e pagamentos ----------

fn set_sale_state(ui: &MainWindow, view: &SaleView) {
    ui.set_sale_title(view.title.as_str().into());
    ui.set_sale_status(view.status_label.as_str().into());
    ui.set_sale_totals(view.totals.as_str().into());
    ui.set_sale_items(model(view.items.clone()));
    ui.set_sale_payments(model(view.payments.clone()));
    ui.set_sale_can_complete(view.can_complete);
    ui.set_sale_can_cancel(view.can_cancel);
    ui.set_sale_can_pay(view.can_pay);
    ui.set_sale_can_schedule_delivery(view.can_schedule_delivery);
    ui.set_sale_existing_delivery_id(view.existing_delivery_id.as_str().into());
    ui.set_confirm_cancel_sale(false);
}

fn set_pay_state(ui: &MainWindow, view: &PaymentView) {
    ui.set_pay_title(view.title.as_str().into());
    ui.set_pay_summary(view.summary.as_str().into());
    ui.set_pay_history(model(view.history.clone()));
    ui.set_pay_has_balance(view.has_balance);
    ui.set_pay_remaining_amount(view.remaining_amount.as_str().into());
}

fn clear_payment_selection(ui: &MainWindow) {
    ui.set_pay_sale_id("".into());
    ui.set_pay_title("Selecione uma venda ou locação".into());
    ui.set_pay_summary("".into());
    ui.set_pay_history(model(Vec::new()));
    ui.set_pay_has_balance(false);
    ui.set_pay_remaining_amount("".into());
    ui.set_pay_amount("".into());
    ui.set_pay_account_index(0);
    ui.set_pay_notes("".into());
}

// ---------- Itens de locação ----------

fn rental_item_form_from_ui(ui: &MainWindow) -> RentalItemForm {
    RentalItemForm {
        id: ui.get_rental_item_id().to_string(),
        name: ui.get_rental_item_name().to_string(),
        description: ui.get_rental_item_description().to_string(),
        category: ui.get_rental_item_category().to_string(),
        price: ui.get_rental_item_price().to_string(),
        notes: ui.get_rental_item_notes().to_string(),
        initial_total: ui.get_rental_item_initial().to_string(),
    }
}

fn fill_rental_item_form(ui: &MainWindow, form: &RentalItemForm) {
    ui.set_rental_item_id(form.id.as_str().into());
    ui.set_rental_item_name(form.name.as_str().into());
    ui.set_rental_item_description(form.description.as_str().into());
    ui.set_rental_item_category(form.category.as_str().into());
    ui.set_rental_item_price(form.price.as_str().into());
    ui.set_rental_item_notes(form.notes.as_str().into());
    ui.set_rental_item_initial(form.initial_total.as_str().into());
    ui.set_confirm_writeoff_rental_item(false);
}

fn clear_rental_item_form(ui: &MainWindow) {
    fill_rental_item_form(
        ui,
        &RentalItemForm {
            initial_total: "0".to_owned(),
            ..RentalItemForm::default()
        },
    );
    ui.set_rental_item_units("".into());
    ui.set_rental_item_reason("".into());
}

// ---------- Locações ----------

fn rental_form_from_ui(ui: &MainWindow) -> RentalForm {
    RentalForm {
        customer_index: ui.get_rental_customer_index(),
        pickup: ui.get_rental_pickup().to_string(),
        expected: ui.get_rental_expected().to_string(),
        discount: ui.get_rental_discount().to_string(),
    }
}

fn set_rental_view(ui: &MainWindow, view: &RentalView) {
    ui.set_rental_title(view.title.as_str().into());
    ui.set_rental_status(view.status_label.as_str().into());
    ui.set_rental_summary(view.summary.as_str().into());
    ui.set_rental_period_text(view.period_text.as_str().into());
    ui.set_rental_total_amount(view.total_amount.as_str().into());
    ui.set_rental_paid_amount(view.paid_amount.as_str().into());
    ui.set_rental_payment_status(view.payment_status_label.as_str().into());
    ui.set_rental_outstanding_units(view.outstanding_units.as_str().into());
    ui.set_rental_lines(model(view.lines.clone()));
    ui.set_rental_line_options(model(view.line_options.clone()));
    ui.set_rental_payments(model(view.payments.clone()));
    ui.set_rental_can_pickup(view.can_pickup);
    ui.set_rental_can_return(view.can_return);
    ui.set_rental_can_pay(view.can_pay);
    ui.set_rental_remaining_amount(view.remaining_amount.as_str().into());
    ui.set_rental_can_cancel(view.can_cancel);
    ui.set_rental_is_closed(view.is_closed);
    ui.set_confirm_cancel_rental(false);

    // Pré-seleciona automaticamente a primeira linha com itens pendentes para evitar clique em vazio.
    let current = ui.get_rental_return_line_index();
    let valid_current = usize::try_from(current)
        .ok()
        .and_then(|idx| view.lines.get(idx))
        .map(|line| line.outstanding.as_str() != "0")
        .unwrap_or(false);
    if !valid_current {
        let next_idx = view
            .lines
            .iter()
            .position(|line| line.outstanding.as_str() != "0")
            .map(|idx| idx as i32)
            .unwrap_or(if view.lines.is_empty() { -1 } else { 0 });
        ui.set_rental_return_line_index(next_idx);
    }
}

fn clear_rental_form(ui: &MainWindow) {
    ui.set_rental_id("".into());
    ui.set_rental_title("Nova locação".into());
    ui.set_rental_summary("".into());
    ui.set_rental_period_text("".into());
    ui.set_rental_total_amount("R$ 0,00".into());
    ui.set_rental_paid_amount("R$ 0,00".into());
    ui.set_rental_payment_status("Pendente".into());
    ui.set_rental_outstanding_units("0".into());
    ui.set_rental_lines(model(Vec::new()));
    ui.set_rental_line_options(model(Vec::new()));
    ui.set_rental_customer_index(-1);
    ui.set_rental_customer_search("".into());
    ui.set_rental_customer_picker_open(false);
    ui.set_rental_customer_matches(model(Vec::new()));
    ui.set_rental_customer_name("".into());
    ui.set_rental_customer_phone("".into());
    ui.set_rental_pickup("".into());
    ui.set_rental_expected("".into());
    ui.set_rental_pickup_date("".into());
    ui.set_rental_pickup_time("".into());
    ui.set_rental_expected_date("".into());
    ui.set_rental_expected_time("".into());
    ui.set_rental_cal_open(0);
    ui.set_rental_discount("0,00".into());
    ui.set_rental_draft(model(Vec::new()));
    ui.set_rental_draft_item_index(-1);
    ui.set_rental_draft_quantity("1".into());
    ui.set_rental_draft_price("".into());
    ui.set_rental_cancel_reason("".into());
    ui.set_rental_return_line_index(-1);
    ui.set_rental_return_returned("0".into());
    ui.set_rental_return_damaged("0".into());
    ui.set_rental_return_lost("0".into());
    ui.set_rental_return_notes("".into());
    ui.set_rental_pay_amount("".into());
    ui.set_rental_pay_notes("".into());
}

// ---------- Entregadores ----------

fn deliverer_form_from_ui(ui: &MainWindow) -> DelivererForm {
    DelivererForm {
        id: ui.get_deliverer_id().to_string(),
        name: ui.get_deliverer_name().to_string(),
        phone: ui.get_deliverer_phone().to_string(),
        document: ui.get_deliverer_document().to_string(),
        notes: ui.get_deliverer_notes().to_string(),
    }
}

fn fill_deliverer_form(ui: &MainWindow, form: &DelivererForm) {
    ui.set_deliverer_id(form.id.as_str().into());
    ui.set_deliverer_name(form.name.as_str().into());
    ui.set_deliverer_phone(form.phone.as_str().into());
    ui.set_deliverer_document(form.document.as_str().into());
    ui.set_deliverer_notes(form.notes.as_str().into());
}

fn clear_deliverer_form(ui: &MainWindow) {
    fill_deliverer_form(ui, &DelivererForm::default());
}

// ---------- Entregas ----------

fn new_delivery_form_from_ui(ui: &MainWindow) -> NewDeliveryForm {
    NewDeliveryForm {
        order_index: ui.get_delivery_new_order_index(),
        phone: ui.get_delivery_new_phone().to_string(),
        fee: ui.get_delivery_new_fee().to_string(),
        notes: ui.get_delivery_new_notes().to_string(),
        scheduled: ui.get_delivery_new_schedule().to_string(),
    }
}

fn clear_new_delivery_form(ui: &MainWindow) {
    ui.set_delivery_new_order_index(-1);
    ui.set_delivery_new_phone("".into());
    ui.set_delivery_new_fee("0,00".into());
    ui.set_delivery_new_notes("".into());
    ui.set_delivery_new_schedule("".into());
}

fn set_delivery_view(ui: &MainWindow, view: &DeliveryView) {
    ui.set_delivery_title(view.title.as_str().into());
    ui.set_delivery_status(view.status_label.as_str().into());
    ui.set_delivery_details(view.details.as_str().into());
    ui.set_delivery_history(model(view.history.clone()));
    ui.set_delivery_can_schedule(view.can_schedule);
    ui.set_delivery_can_assign(view.can_assign);
    ui.set_delivery_can_depart(view.can_depart);
    ui.set_delivery_needs_deliverer(view.needs_deliverer_to_depart);
    ui.set_delivery_can_complete(view.can_complete);
    ui.set_delivery_can_fail(view.can_fail);
    ui.set_delivery_can_cancel(view.can_cancel);
    ui.set_delivery_is_closed(view.is_closed);
    ui.set_confirm_fail_delivery(false);
    ui.set_confirm_cancel_delivery(false);
}

fn clear_delivery_selection(ui: &MainWindow) {
    ui.set_delivery_id("".into());
    ui.set_delivery_title("Nova entrega".into());
    ui.set_delivery_status("".into());
    ui.set_delivery_details("".into());
    ui.set_delivery_history(model(Vec::new()));
    ui.set_delivery_can_schedule(false);
    ui.set_delivery_can_assign(false);
    ui.set_delivery_can_depart(false);
    ui.set_delivery_needs_deliverer(false);
    ui.set_delivery_can_complete(false);
    ui.set_delivery_can_fail(false);
    ui.set_delivery_can_cancel(false);
    ui.set_delivery_is_closed(false);
    ui.set_confirm_fail_delivery(false);
    ui.set_confirm_cancel_delivery(false);
    ui.set_delivery_schedule_text("".into());
    ui.set_delivery_deliverer_index(-1);
    ui.set_delivery_received_by("".into());
    ui.set_delivery_note("".into());
    ui.set_delivery_reason("".into());
}

// ---------- Fluxo de caixa ----------

fn cash_filter_from_ui(ui: &MainWindow) -> CashMovementFilterForm {
    CashMovementFilterForm {
        from: ui.get_cash_filter_from().to_string(),
        to: ui.get_cash_filter_to().to_string(),
        account_index: ui.get_cash_filter_account_index(),
        category_index: ui.get_cash_filter_category_index(),
        kind_index: ui.get_cash_filter_kind_index(),
    }
}

fn new_cash_movement_form_from_ui(ui: &MainWindow) -> NewCashMovementForm {
    NewCashMovementForm {
        kind_index: ui.get_cash_new_kind_index(),
        account_index: ui.get_cash_new_account_index(),
        to_account_index: ui.get_cash_new_to_account_index(),
        category_index: ui.get_cash_new_category_index(),
        amount: ui.get_cash_new_amount().to_string(),
        occurred_at: ui.get_cash_new_occurred().to_string(),
        description: ui.get_cash_new_description().to_string(),
    }
}

fn cash_account_form_from_ui(ui: &MainWindow) -> CashAccountForm {
    CashAccountForm {
        id: ui.get_cash_account_id().to_string(),
        name: ui.get_cash_account_name().to_string(),
        kind_index: ui.get_cash_account_kind_index(),
        initial_balance: ui.get_cash_account_initial().to_string(),
        notes: ui.get_cash_account_notes().to_string(),
    }
}

fn fill_cash_account_form(ui: &MainWindow, form: &CashAccountForm) {
    ui.set_cash_account_id(form.id.as_str().into());
    ui.set_cash_account_name(form.name.as_str().into());
    ui.set_cash_account_kind_index(form.kind_index);
    ui.set_cash_account_initial(form.initial_balance.as_str().into());
    ui.set_cash_account_notes(form.notes.as_str().into());
}

fn clear_cash_account_form(ui: &MainWindow) {
    fill_cash_account_form(
        ui,
        &CashAccountForm {
            initial_balance: "0,00".to_owned(),
            ..CashAccountForm::default()
        },
    );
}

fn cash_category_form_from_ui(ui: &MainWindow) -> CashCategoryForm {
    CashCategoryForm {
        id: ui.get_cash_category_id().to_string(),
        name: ui.get_cash_category_name().to_string(),
        kind_index: ui.get_cash_category_kind_index(),
    }
}

fn fill_cash_category_form(ui: &MainWindow, form: &CashCategoryForm) {
    ui.set_cash_category_id(form.id.as_str().into());
    ui.set_cash_category_name(form.name.as_str().into());
    ui.set_cash_category_kind_index(form.kind_index);
}

fn clear_cash_category_form(ui: &MainWindow) {
    fill_cash_category_form(ui, &CashCategoryForm::default());
}

fn wire_pdv(ui: &MainWindow, controller: &Rc<RefCell<Controller>>) {
    let cart: Rc<RefCell<Vec<PdvCartLine>>> = Rc::new(RefCell::new(Vec::new()));
    let payment_lines: Rc<RefCell<Vec<PdvPaymentLine>>> = Rc::new(RefCell::new(Vec::new()));
    let last_receipt_meta: Rc<RefCell<(Option<i64>, Option<i64>)>> =
        Rc::new(RefCell::new((None, None)));

    let sync_pdv = |ui: &MainWindow,
                    c: &Controller,
                    lines: &[PdvCartLine],
                    payments: &[PdvPaymentLine]| {
        let rows: Vec<PdvCartRow> = lines
            .iter()
            .map(|line| PdvCartRow {
                product_id: line.product_id.as_str().into(),
                sku: line.sku.as_str().into(),
                name: line.name.as_str().into(),
                quantity: line.quantity as i32,
                unit_price: Money::from_cents(line.unit_price_cents).to_string().into(),
                line_total: Money::from_cents(line.line_total_cents()).to_string().into(),
            })
            .collect();
        ui.set_pdv_cart(model(rows));

        let pay_rows: Vec<PdvPaymentRow> = payments
            .iter()
            .map(|p| PdvPaymentRow {
                method: p.method_label.as_str().into(),
                account: p.account_label.as_str().into(),
                amount: Money::from_cents(p.amount_cents).to_string().into(),
            })
            .collect();
        ui.set_pdv_payment_lines(model(pay_rows));

        let discount = ui.get_pdv_order_discount();
        let tendered = ui.get_pdv_amount_tendered();
        let method = ui.get_pdv_payment_method_index();
        let totals = c.pdv_totals(lines, discount.as_str(), payments, tendered.as_str(), method);
        ui.set_pdv_subtotal_text(totals.subtotal_text.into());
        ui.set_pdv_discount_text(totals.discount_text.into());
        ui.set_pdv_total_text(totals.total_text.into());
        ui.set_pdv_paid_text(totals.paid_text.into());
        ui.set_pdv_remaining_text(totals.remaining_text.into());
        ui.set_pdv_change_text(totals.change_text.into());
        ui.set_pdv_item_count(totals.item_count);
    };

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_pdv_search_products(move || {
        let Some(ui) = weak.upgrade() else { return };
        let search = ui.get_pdv_product_search();
        let cat_idx = ui.get_pdv_category_index();
        match c.borrow_mut().pdv_product_rows_filtered(search.as_str(), cat_idx) {
            Ok(rows) => {
                ui.set_pdv_products(model(rows));
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let cart_ref = Rc::clone(&cart);
    let pay_ref = Rc::clone(&payment_lines);
    ui.on_pdv_add_product(move |product_id: SharedString| {
        let Some(ui) = weak.upgrade() else { return };
        let line = match c.borrow_mut().pdv_cart_line_for_product(product_id.as_str()) {
            Ok(line) => line,
            Err(error) => {
                show_message(&ui, &error, true);
                return;
            }
        };
        {
            let mut lines = cart_ref.borrow_mut();
            if let Some(existing) = lines.iter_mut().find(|item| item.product_id == line.product_id) {
                if existing.quantity >= existing.max_stock {
                    show_message(
                        &ui,
                        &format!(
                            "Quantidade máxima em estoque atingida para \"{}\".",
                            existing.name
                        ),
                        true,
                    );
                    return;
                }
                existing.quantity += 1;
            } else {
                lines.push(line);
            }
        }
        sync_pdv(&ui, &c.borrow(), &cart_ref.borrow(), &pay_ref.borrow());
        show_message(&ui, "", false);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let cart_ref = Rc::clone(&cart);
    let pay_ref = Rc::clone(&payment_lines);
    ui.on_pdv_increment_item(move |idx: i32| {
        let Some(ui) = weak.upgrade() else { return };
        {
            let mut lines = cart_ref.borrow_mut();
            if let Some(item) = lines.get_mut(idx as usize) {
                if item.quantity >= item.max_stock {
                    show_message(
                        &ui,
                        &format!("Estoque máximo ({}) atingido para \"{}\".", item.max_stock, item.name),
                        true,
                    );
                    return;
                }
                item.quantity += 1;
            }
        }
        sync_pdv(&ui, &c.borrow(), &cart_ref.borrow(), &pay_ref.borrow());
        show_message(&ui, "", false);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let cart_ref = Rc::clone(&cart);
    let pay_ref = Rc::clone(&payment_lines);
    ui.on_pdv_decrement_item(move |idx: i32| {
        let Some(ui) = weak.upgrade() else { return };
        {
            let mut lines = cart_ref.borrow_mut();
            let index = idx as usize;
            if let Some(item) = lines.get_mut(index) {
                if item.quantity > 1 {
                    item.quantity -= 1;
                } else {
                    lines.remove(index);
                }
            }
        }
        sync_pdv(&ui, &c.borrow(), &cart_ref.borrow(), &pay_ref.borrow());
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let cart_ref = Rc::clone(&cart);
    let pay_ref = Rc::clone(&payment_lines);
    ui.on_pdv_remove_item(move |idx: i32| {
        let Some(ui) = weak.upgrade() else { return };
        {
            let mut lines = cart_ref.borrow_mut();
            let index = idx as usize;
            if index < lines.len() {
                lines.remove(index);
            }
        }
        sync_pdv(&ui, &c.borrow(), &cart_ref.borrow(), &pay_ref.borrow());
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let cart_ref = Rc::clone(&cart);
    let pay_ref = Rc::clone(&payment_lines);
    ui.on_pdv_clear_cart(move || {
        let Some(ui) = weak.upgrade() else { return };
        cart_ref.borrow_mut().clear();
        pay_ref.borrow_mut().clear();
        ui.set_pdv_order_discount("".into());
        ui.set_pdv_amount_tendered("".into());
        ui.set_pdv_notes("".into());
        sync_pdv(&ui, &c.borrow(), &cart_ref.borrow(), &pay_ref.borrow());
        show_message(&ui, "", false);
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let cart_ref = Rc::clone(&cart);
    let pay_ref = Rc::clone(&payment_lines);
    ui.on_pdv_add_payment(move || {
        let Some(ui) = weak.upgrade() else { return };
        let method_idx = ui.get_pdv_payment_method_index();
        let account_idx = ui.get_pdv_account_index();
        let account_options = ui.get_pdv_account_options();
        let account_label = account_options
            .row_data(account_idx as usize)
            .map(|s| s.to_string())
            .unwrap_or_else(|| "Caixa padrão".to_owned());
        let amount_str = ui.get_pdv_amount_tendered();
        let discount_str = ui.get_pdv_order_discount();

        let remaining_cents = {
            let lines = cart_ref.borrow();
            let pays = pay_ref.borrow();
            c.borrow()
                .pdv_totals(&lines, discount_str.as_str(), &pays, amount_str.as_str(), method_idx)
                .remaining_cents
        };

        let built = c.borrow_mut().pdv_build_payment_line(
            method_idx,
            account_idx,
            &account_label,
            amount_str.as_str(),
            remaining_cents,
        );
        match built {
            Ok(line) => {
                pay_ref.borrow_mut().push(line);
                ui.set_pdv_amount_tendered("".into());
                sync_pdv(&ui, &c.borrow(), &cart_ref.borrow(), &pay_ref.borrow());
                show_message(&ui, "", false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let cart_ref = Rc::clone(&cart);
    let pay_ref = Rc::clone(&payment_lines);
    ui.on_pdv_remove_payment(move |idx: i32| {
        let Some(ui) = weak.upgrade() else { return };
        {
            let mut pays = pay_ref.borrow_mut();
            let index = idx as usize;
            if index < pays.len() {
                pays.remove(index);
            }
        }
        sync_pdv(&ui, &c.borrow(), &cart_ref.borrow(), &pay_ref.borrow());
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_pdv_search_customers(move || {
        let Some(ui) = weak.upgrade() else { return };
        let query = ui.get_pdv_customer_search();
        let matches = c.borrow().search_pdv_customers(query.as_str());
        ui.set_pdv_customer_matches(model(matches));
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    ui.on_pdv_select_customer(move |index: i32| {
        let Some(ui) = weak.upgrade() else { return };
        ui.set_pdv_customer_index(index);
        ui.set_pdv_customer_picker_open(false);
        ui.set_pdv_customer_search("".into());
        ui.set_pdv_customer_matches(model(Vec::new()));
        let (name, phone) = c.borrow().pdv_customer_info(index);
        ui.set_pdv_customer_name(name.into());
        ui.set_pdv_customer_phone(phone.into());
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let cart_ref = Rc::clone(&cart);
    let pay_ref = Rc::clone(&payment_lines);
    ui.on_pdv_totals_changed(move || {
        let Some(ui) = weak.upgrade() else { return };
        sync_pdv(&ui, &c.borrow(), &cart_ref.borrow(), &pay_ref.borrow());
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let cart_ref = Rc::clone(&cart);
    let pay_ref = Rc::clone(&payment_lines);
    let meta_ref = Rc::clone(&last_receipt_meta);
    ui.on_pdv_checkout(move || {
        let Some(ui) = weak.upgrade() else { return };
        let customer_idx = ui.get_pdv_customer_index();
        let discount = ui.get_pdv_order_discount();
        let method_idx = ui.get_pdv_payment_method_index();
        let tendered = ui.get_pdv_amount_tendered();
        let account_idx = ui.get_pdv_account_index();
        let notes = ui.get_pdv_notes();

        let outcome = {
            let lines = cart_ref.borrow();
            let pays = pay_ref.borrow();
            c.borrow_mut().pdv_checkout(
                customer_idx,
                &lines,
                discount.as_str(),
                &pays,
                method_idx,
                tendered.as_str(),
                account_idx,
                notes.as_str(),
            )
        };

        match outcome {
            Ok(feedback) => {
                *meta_ref.borrow_mut() = (
                    Some(feedback.amount_tendered_cents),
                    Some(feedback.change_due_cents),
                );
                ui.set_pdv_last_sale_id(feedback.sale_id.into());
                ui.set_pdv_last_sale_number(feedback.sale_number.into());
                ui.set_pdv_last_receipt_text(feedback.receipt_text.into());
                cart_ref.borrow_mut().clear();
                pay_ref.borrow_mut().clear();
                ui.set_pdv_customer_index(0);
                ui.set_pdv_customer_name("Consumidor Final (Avulso)".into());
                ui.set_pdv_customer_phone("".into());
                ui.set_pdv_customer_search("".into());
                ui.set_pdv_customer_picker_open(false);
                ui.set_pdv_customer_matches(model(Vec::new()));
                ui.set_pdv_order_discount("".into());
                ui.set_pdv_amount_tendered("".into());
                ui.set_pdv_notes("".into());
                sync_pdv(&ui, &c.borrow(), &cart_ref.borrow(), &pay_ref.borrow());
                refresh_or_report(&ui, &c);
                show_message(&ui, &feedback.message, false);
            }
            Err(error) => show_message(&ui, &error, true),
        }
    });

    let weak = ui.as_weak();
    let c = Rc::clone(controller);
    let meta_ref = Rc::clone(&last_receipt_meta);
    ui.on_pdv_print_last_receipt(move || {
        let Some(ui) = weak.upgrade() else { return };
        let sale_id = ui.get_pdv_last_sale_id();
        if sale_id.is_empty() {
            return;
        }
        let (tendered_cents, change_cents) = *meta_ref.borrow();
        match c
            .borrow_mut()
            .print_sale_receipt(sale_id.as_str(), tendered_cents, change_cents)
        {
            Ok(msg) => show_message(&ui, &msg, false),
            Err(error) => show_message(&ui, &error, true),
        }
    });
}