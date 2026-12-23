//! Rotas estendidas da API v1: categorias, clientes, pedidos (consulta/cancelamento),
//! movimentações de estoque, entregadores/entregas, fluxo de caixa e relatórios.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use chrono::{Local, NaiveDate};
use gestao_comercial_core::application::cash_flow::{CashFlow, SummaryGranularity};
use gestao_comercial_core::application::catalog::Catalog;
use gestao_comercial_core::application::clock::SystemClock;
use gestao_comercial_core::application::customers::Customers;
use gestao_comercial_core::application::deliveries::{Deliveries, NewDeliveryInput};
use gestao_comercial_core::application::error::AppError;
use gestao_comercial_core::application::issuer::IssuerService;
use gestao_comercial_core::application::orders::Orders;
use gestao_comercial_core::application::reports::{ReportKind, Reports};
use gestao_comercial_core::application::stock::StockControl;
use gestao_comercial_core::domain::cash_flow::{
    AccountKind, CashAccount, CashAccountData, CashCategory, CashCategoryKind, CashMovement,
};
use gestao_comercial_core::domain::customer::{Address, Customer, CustomerData, PersonType};
use gestao_comercial_core::domain::deliverer::{Deliverer, DelivererData};
use gestao_comercial_core::domain::delivery::Delivery;
use gestao_comercial_core::domain::issuer::{Issuer, IssuerData, TaxRegime};
use gestao_comercial_core::domain::order::Order;
use gestao_comercial_core::domain::repositories::{
    CashMovementFilter, CustomerFilter, DeliveryFilter, OrderFilter,
};
use gestao_comercial_core::domain::value_objects::Money;
use gestao_comercial_core::infrastructure::auth_store;
use gestao_comercial_protocol::{
    AccountBalanceDto, AssignDeliveryRequest, CancelReasonRequest, CashAccountDto, CashCategoryDto,
    CashFlowSummaryDto, CashMovementDto, CategoryDto, CompleteDeliveryRequest,
    CreateCashAccountRequest, CreateCashCategoryRequest, CreateDelivererRequest,
    CreateDeliveryRequest, CustomerDto, DelivererDto, DeliveryDto, DeliveryPanelDto, IssuerDto,
    OrderDto, OrderItemDto, PeriodBucketDto, RecordCashMovementRequest, RecordTransferRequest,
    ReportTableDto, Role, ServerEvent, SetActiveRequest, StockMovementDto, UpsertCategoryRequest,
    UpsertCustomerRequest, UpsertIssuerRequest,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::idempotency::{extract_idempotency_key, run_idempotent_write};
use crate::AppState;

pub fn extended_router() -> Router<AppState> {
    Router::new()
        // Categorias e Movimentações de Estoque
        .route("/api/v1/categories", get(list_categories).post(create_category))
        .route("/api/v1/categories/:id", put(rename_category))
        .route("/api/v1/categories/:id/active", patch(set_category_active))
        .route("/api/v1/products/:id/movements", get(list_product_movements))
        // Clientes
        .route("/api/v1/customers", get(list_customers).post(create_customer))
        .route("/api/v1/customers/:id", put(update_customer))
        .route("/api/v1/customers/:id/active", patch(set_customer_active))
        // Pedidos (consulta e cancelamento)
        .route("/api/v1/orders", get(list_orders))
        .route("/api/v1/orders/:id/cancel", post(cancel_order))
        // Entregadores e Entregas
        .route("/api/v1/deliverers", get(list_deliverers).post(create_deliverer))
        .route("/api/v1/deliveries", get(list_deliveries).post(create_delivery))
        .route("/api/v1/deliveries/panel", get(delivery_panel))
        .route("/api/v1/deliveries/:id/assign", post(assign_delivery))
        .route("/api/v1/deliveries/:id/depart", post(depart_delivery))
        .route("/api/v1/deliveries/:id/complete", post(complete_delivery))
        .route("/api/v1/deliveries/:id/fail", post(fail_delivery))
        .route("/api/v1/deliveries/:id/cancel", post(cancel_delivery))
        // Fluxo de Caixa (Gerente / Admin)
        .route("/api/v1/cash/accounts", get(list_cash_accounts).post(create_cash_account))
        .route("/api/v1/cash/balances", get(list_cash_balances))
        .route("/api/v1/cash/categories", get(list_cash_categories).post(create_cash_category))
        .route("/api/v1/cash/movements", get(list_cash_movements))
        .route("/api/v1/cash/income", post(record_cash_income))
        .route("/api/v1/cash/expense", post(record_cash_expense))
        .route("/api/v1/cash/transfer", post(record_cash_transfer))
        .route("/api/v1/cash/summary", get(cash_flow_summary))
        // Relatórios (Gerente / Admin)
        .route("/api/v1/reports/:slug", get(build_report))
        // Emitente
        .route("/api/v1/issuer", get(get_issuer).put(save_issuer))
}

// ---------- Categorias e Movimentações ----------

#[derive(Debug, Deserialize, Default)]
struct ActiveQuery {
    #[serde(default)]
    only_active: bool,
}

async fn list_categories(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<ActiveQuery>,
) -> Result<Json<Vec<CategoryDto>>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let list = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let cats = Catalog::new(db, &clock).list_categories(q.only_active)?;
            let mut out = Vec::with_capacity(cats.len());
            for c in cats {
                let version = auth_store::current_version_of(db.connection(), "categories", c.id())?;
                out.push(CategoryDto {
                    id: c.id(),
                    name: c.name().to_owned(),
                    active: c.is_active(),
                    version,
                });
            }
            Ok(out)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(list))
}

async fn create_category(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<UpsertCategoryRequest>,
) -> Result<(StatusCode, Json<CategoryDto>), ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let cat = Catalog::new(db, &clock).create_category(&req.name)?;
            Ok(CategoryDto {
                id: cat.id(),
                name: cat.name().to_owned(),
                active: cat.is_active(),
                version: 1,
            })
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::CatalogChanged);
    Ok((StatusCode::CREATED, Json(dto)))
}

async fn rename_category(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<UpsertCategoryRequest>,
) -> Result<Json<CategoryDto>, ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            if let Some(expected) = req.expected_version {
                auth_store::ensure_version(db.connection(), "categories", id, expected)?;
            }
            let clock = SystemClock;
            let cat = Catalog::new(db, &clock).rename_category(id, &req.name)?;
            let version = auth_store::current_version_of(db.connection(), "categories", id)?;
            Ok(CategoryDto {
                id: cat.id(),
                name: cat.name().to_owned(),
                active: cat.is_active(),
                version,
            })
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::CatalogChanged);
    Ok(Json(dto))
}

async fn set_category_active(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<SetActiveRequest>,
) -> Result<Json<CategoryDto>, ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            if let Some(expected) = req.expected_version {
                auth_store::ensure_version(db.connection(), "categories", id, expected)?;
            }
            let clock = SystemClock;
            let cat = Catalog::new(db, &clock).set_category_active(id, req.active)?;
            let version = auth_store::current_version_of(db.connection(), "categories", id)?;
            Ok(CategoryDto {
                id: cat.id(),
                name: cat.name().to_owned(),
                active: cat.is_active(),
                version,
            })
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::CatalogChanged);
    Ok(Json(dto))
}

async fn list_product_movements(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(product_id): Path<Uuid>,
) -> Result<Json<Vec<StockMovementDto>>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let list = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let movements = StockControl::new(db, &clock).movements_for(product_id)?;
            Ok(movements
                .into_iter()
                .map(|m| StockMovementDto {
                    id: m.id(),
                    product_id: m.product_id(),
                    kind: m.kind().as_str().to_owned(),
                    delta: m.delta(),
                    balance_after: m.balance_after(),
                    reason: m.reason().to_owned(),
                    occurred_at: m.occurred_at(),
                })
                .collect())
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(list))
}

// ---------- Clientes ----------

#[derive(Debug, Deserialize, Default)]
struct SearchQuery {
    text: Option<String>,
    #[serde(default)]
    include_inactive: bool,
}

async fn list_customers(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Vec<CustomerDto>>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let list = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let customers = Customers::new(db, &clock).search(&CustomerFilter {
                text: q.text,
                include_inactive: q.include_inactive,
            })?;
            let mut out = Vec::with_capacity(customers.len());
            for c in &customers {
                let version = auth_store::current_version_of(db.connection(), "customers", c.id())?;
                out.push(customer_to_dto(c, version));
            }
            Ok(out)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(list))
}

async fn create_customer(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<UpsertCustomerRequest>,
) -> Result<(StatusCode, Json<CustomerDto>), ApiError> {
    auth.require_role(Role::Operator)?;
    let data = parse_customer_data(req)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let customer = Customers::new(db, &clock).register(data)?;
            Ok(customer_to_dto(&customer, 1))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::CustomerChanged { customer_id: dto.id });
    Ok((StatusCode::CREATED, Json(dto)))
}

async fn update_customer(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<UpsertCustomerRequest>,
) -> Result<Json<CustomerDto>, ApiError> {
    auth.require_role(Role::Operator)?;
    let expected = req.expected_version;
    let data = parse_customer_data(req)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            if let Some(v) = expected {
                auth_store::ensure_version(db.connection(), "customers", id, v)?;
            }
            let clock = SystemClock;
            let customer = Customers::new(db, &clock).update(id, data)?;
            let version = auth_store::current_version_of(db.connection(), "customers", id)?;
            Ok(customer_to_dto(&customer, version))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::CustomerChanged { customer_id: id });
    Ok(Json(dto))
}

async fn set_customer_active(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<SetActiveRequest>,
) -> Result<Json<CustomerDto>, ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            if let Some(v) = req.expected_version {
                auth_store::ensure_version(db.connection(), "customers", id, v)?;
            }
            let clock = SystemClock;
            let customer = Customers::new(db, &clock).set_active(id, req.active)?;
            let version = auth_store::current_version_of(db.connection(), "customers", id)?;
            Ok(customer_to_dto(&customer, version))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::CustomerChanged { customer_id: id });
    Ok(Json(dto))
}

// ---------- Pedidos ----------

async fn list_orders(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<OrderDto>>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let list = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let orders = Orders::new(db, &clock).list(&OrderFilter::default())?;
            let mut out = Vec::with_capacity(orders.len());
            for o in &orders {
                let version = auth_store::current_version_of(db.connection(), "orders", o.id())?;
                out.push(order_to_dto(o, version));
            }
            Ok(out)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(list))
}

async fn cancel_order(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<OrderDto>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let order = Orders::new(db, &clock).cancel(id)?;
            let version = auth_store::current_version_of(db.connection(), "orders", id)?;
            Ok(order_to_dto(&order, version))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::OrderChanged { order_id: id });
    Ok(Json(dto))
}

// ---------- Entregadores e Entregas ----------

async fn list_deliverers(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<ActiveQuery>,
) -> Result<Json<Vec<DelivererDto>>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let list = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let items = Deliveries::new(db, &clock).list_deliverers(q.only_active)?;
            let mut out = Vec::with_capacity(items.len());
            for d in &items {
                let version = auth_store::current_version_of(db.connection(), "deliverers", d.id())?;
                out.push(deliverer_to_dto(d, version));
            }
            Ok(out)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(list))
}

async fn create_deliverer(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateDelivererRequest>,
) -> Result<(StatusCode, Json<DelivererDto>), ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let data = DelivererData {
                name: req.name,
                phone: req.phone,
                document: req.document,
                notes: req.notes,
            };
            let d = Deliveries::new(db, &clock).register_deliverer(data)?;
            Ok(deliverer_to_dto(&d, 1))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok((StatusCode::CREATED, Json(dto)))
}

async fn list_deliveries(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<DeliveryDto>>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let list = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let items = Deliveries::new(db, &clock).search(&DeliveryFilter::default())?;
            let mut out = Vec::with_capacity(items.len());
            for d in &items {
                let version = auth_store::current_version_of(db.connection(), "deliveries", d.id())?;
                out.push(delivery_to_dto(d, version));
            }
            Ok(out)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(list))
}

async fn delivery_panel(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<DeliveryPanelDto>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let panel = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let p = Deliveries::new(db, &clock).panel()?;
            Ok(DeliveryPanelDto {
                today: p.today,
                upcoming: p.upcoming,
                overdue: p.overdue,
                awaiting_deliverer: p.awaiting_deliverer,
                assigned: p.assigned,
                in_progress: p.in_progress,
                completed: p.completed,
                not_delivered: p.not_delivered,
                cancelled: p.cancelled,
            })
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(panel))
}

async fn create_delivery(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Json(req): Json<CreateDeliveryRequest>,
) -> Result<Response, ApiError> {
    auth.require_role(Role::Operator)?;
    let key = extract_idempotency_key(&headers);
    let actor_id = auth.actor.user_id;

    run_idempotent_write(
        &state,
        actor_id,
        key,
        "POST /api/v1/deliveries",
        StatusCode::CREATED,
        move |db| {
            let clock = SystemClock;
            let input = NewDeliveryInput {
                contact_phone: req.contact_phone,
                fee: Money::from_cents(req.fee_cents),
                notes: req.notes,
                scheduled_for: req.scheduled_for,
            };
            let d = Deliveries::new(db, &clock).create_for_order(req.order_id, input)?;
            let version = auth_store::current_version_of(db.connection(), "deliveries", d.id())?;
            Ok((
                delivery_to_dto(&d, version),
                vec![ServerEvent::DeliveryChanged { delivery_id: d.id() }],
            ))
        },
    )
    .await
}

async fn assign_delivery(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<AssignDeliveryRequest>,
) -> Result<StatusCode, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            Deliveries::new(db, &clock).assign(id, req.deliverer_id)?;
            Ok(())
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::DeliveryChanged { delivery_id: id });
    Ok(StatusCode::NO_CONTENT)
}

async fn depart_delivery(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> Result<Json<DeliveryDto>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let d = Deliveries::new(db, &clock).depart(id)?;
            let version = auth_store::current_version_of(db.connection(), "deliveries", id)?;
            Ok(delivery_to_dto(&d, version))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::DeliveryChanged { delivery_id: id });
    Ok(Json(dto))
}

async fn complete_delivery(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<CompleteDeliveryRequest>,
) -> Result<Json<DeliveryDto>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let d = Deliveries::new(db, &clock).complete(id, &req.received_by, &req.notes)?;
            let version = auth_store::current_version_of(db.connection(), "deliveries", id)?;
            Ok(delivery_to_dto(&d, version))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::DeliveryChanged { delivery_id: id });
    Ok(Json(dto))
}

async fn fail_delivery(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<CancelReasonRequest>,
) -> Result<Json<DeliveryDto>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let d = Deliveries::new(db, &clock).fail(id, &req.reason)?;
            let version = auth_store::current_version_of(db.connection(), "deliveries", id)?;
            Ok(delivery_to_dto(&d, version))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::DeliveryChanged { delivery_id: id });
    Ok(Json(dto))
}

async fn cancel_delivery(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<CancelReasonRequest>,
) -> Result<Json<DeliveryDto>, ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let d = Deliveries::new(db, &clock).cancel(id, &req.reason)?;
            let version = auth_store::current_version_of(db.connection(), "deliveries", id)?;
            Ok(delivery_to_dto(&d, version))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::DeliveryChanged { delivery_id: id });
    Ok(Json(dto))
}

// ---------- Fluxo de Caixa (Gerente / Admin) ----------

async fn list_cash_accounts(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<ActiveQuery>,
) -> Result<Json<Vec<CashAccountDto>>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let list = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let items = CashFlow::new(db, &clock).list_accounts(q.only_active)?;
            let mut out = Vec::with_capacity(items.len());
            for a in &items {
                let version = auth_store::current_version_of(db.connection(), "cash_accounts", a.id())?;
                out.push(cash_account_to_dto(a, version));
            }
            Ok(out)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(list))
}

async fn list_cash_balances(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<ActiveQuery>,
) -> Result<Json<Vec<AccountBalanceDto>>, ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let list = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let balances = CashFlow::new(db, &clock).account_balances(q.only_active)?;
            let mut out = Vec::with_capacity(balances.len());
            for b in balances {
                let version =
                    auth_store::current_version_of(db.connection(), "cash_accounts", b.account.id())?;
                out.push(AccountBalanceDto {
                    account: cash_account_to_dto(&b.account, version),
                    total_in_cents: b.total_in.cents(),
                    total_out_cents: b.total_out.cents(),
                    current_balance_cents: b.current_balance.cents(),
                });
            }
            Ok(out)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(list))
}

async fn create_cash_account(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateCashAccountRequest>,
) -> Result<(StatusCode, Json<CashAccountDto>), ApiError> {
    auth.require_role(Role::Manager)?;
    let kind = AccountKind::parse(&req.kind)
        .ok_or_else(|| ApiError::bad_request("tipo de conta inválido (use cash, bank ou pix)"))?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let data = CashAccountData {
                name: req.name,
                kind,
                notes: req.notes,
            };
            let account = CashFlow::new(db, &clock)
                .create_account(data, Money::from_cents(req.initial_balance_cents))?;
            Ok(cash_account_to_dto(&account, 1))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::CashFlowChanged);
    Ok((StatusCode::CREATED, Json(dto)))
}

async fn list_cash_categories(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<ActiveQuery>,
) -> Result<Json<Vec<CashCategoryDto>>, ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let list = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let items = CashFlow::new(db, &clock).list_categories(None, q.only_active)?;
            let mut out = Vec::with_capacity(items.len());
            for c in &items {
                let version =
                    auth_store::current_version_of(db.connection(), "cash_categories", c.id())?;
                out.push(cash_category_to_dto(c, version));
            }
            Ok(out)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(list))
}

async fn create_cash_category(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateCashCategoryRequest>,
) -> Result<(StatusCode, Json<CashCategoryDto>), ApiError> {
    auth.require_role(Role::Manager)?;
    let kind = CashCategoryKind::parse(&req.kind)
        .ok_or_else(|| ApiError::bad_request("tipo de categoria inválido (use income ou expense)"))?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let c = CashFlow::new(db, &clock).create_category(&req.name, kind)?;
            Ok(cash_category_to_dto(&c, 1))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    let _ = state.events.send(ServerEvent::CashFlowChanged);
    Ok((StatusCode::CREATED, Json(dto)))
}

async fn list_cash_movements(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<CashMovementDto>>, ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let list = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let items = CashFlow::new(db, &clock).list_movements(&CashMovementFilter::default())?;
            Ok(items.iter().map(cash_movement_to_dto).collect())
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(list))
}

async fn record_cash_income(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Json(req): Json<RecordCashMovementRequest>,
) -> Result<Response, ApiError> {
    auth.require_role(Role::Manager)?;
    let key = extract_idempotency_key(&headers);
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    run_idempotent_write(
        &state,
        actor_id,
        key,
        "POST /api/v1/cash/income",
        StatusCode::CREATED,
        move |db| {
            let clock = SystemClock;
            let m = CashFlow::new(db, &clock).record_income(
                req.account_id,
                req.category_id,
                Money::from_cents(req.amount_cents),
                req.occurred_at,
                &req.description,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "receita_caixa",
                "fluxo_caixa",
                Some(m.id()),
                &format!("valor_centavos={}", m.amount().cents()),
                now,
            )?;
            Ok((cash_movement_to_dto(&m), vec![ServerEvent::CashFlowChanged]))
        },
    )
    .await
}

async fn record_cash_expense(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Json(req): Json<RecordCashMovementRequest>,
) -> Result<Response, ApiError> {
    auth.require_role(Role::Manager)?;
    let key = extract_idempotency_key(&headers);
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    run_idempotent_write(
        &state,
        actor_id,
        key,
        "POST /api/v1/cash/expense",
        StatusCode::CREATED,
        move |db| {
            let clock = SystemClock;
            let m = CashFlow::new(db, &clock).record_expense(
                req.account_id,
                req.category_id,
                Money::from_cents(req.amount_cents),
                req.occurred_at,
                &req.description,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "despesa_caixa",
                "fluxo_caixa",
                Some(m.id()),
                &format!("valor_centavos={}", m.amount().cents()),
                now,
            )?;
            Ok((cash_movement_to_dto(&m), vec![ServerEvent::CashFlowChanged]))
        },
    )
    .await
}

async fn record_cash_transfer(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Json(req): Json<RecordTransferRequest>,
) -> Result<Response, ApiError> {
    auth.require_role(Role::Manager)?;
    let key = extract_idempotency_key(&headers);
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    run_idempotent_write(
        &state,
        actor_id,
        key,
        "POST /api/v1/cash/transfer",
        StatusCode::CREATED,
        move |db| {
            let clock = SystemClock;
            let (out_m, in_m) = CashFlow::new(db, &clock).record_transfer(
                req.from_account_id,
                req.to_account_id,
                Money::from_cents(req.amount_cents),
                req.occurred_at,
                &req.description,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "transferencia_caixa",
                "fluxo_caixa",
                Some(out_m.id()),
                &format!("valor_centavos={}", out_m.amount().cents()),
                now,
            )?;
            Ok((
                vec![cash_movement_to_dto(&out_m), cash_movement_to_dto(&in_m)],
                vec![ServerEvent::CashFlowChanged],
            ))
        },
    )
    .await
}

#[derive(Debug, Deserialize)]
struct CashSummaryQuery {
    from: NaiveDate,
    to: NaiveDate,
    #[serde(default)]
    granularity: i32,
}

async fn cash_flow_summary(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<CashSummaryQuery>,
) -> Result<Json<CashFlowSummaryDto>, ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let s = CashFlow::new(db, &clock).summary(
                q.from,
                q.to,
                SummaryGranularity::from_index(q.granularity),
            )?;
            Ok(CashFlowSummaryDto {
                income_cents: s.income.cents(),
                expense_cents: s.expense.cents(),
                net_cents: s.net.cents(),
                consolidated_balance_cents: s.consolidated_balance.cents(),
                pending_receivables_cents: s.pending_receivables.cents(),
                projected_balance_cents: s.projected_balance.cents(),
                buckets: s
                    .buckets
                    .into_iter()
                    .map(|b| PeriodBucketDto {
                        label: b.label,
                        income_cents: b.income.cents(),
                        expense_cents: b.expense.cents(),
                        net_cents: b.net.cents(),
                    })
                    .collect(),
            })
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(dto))
}

// ---------- Relatórios (Gerente / Admin) ----------

#[derive(Debug, Deserialize)]
struct PeriodQuery {
    from: NaiveDate,
    to: NaiveDate,
}

async fn build_report(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(slug): Path<String>,
    Query(q): Query<PeriodQuery>,
) -> Result<Json<ReportTableDto>, ApiError> {
    auth.require_role(Role::Manager)?;
    let kind = ReportKind::ALL
        .into_iter()
        .find(|k| k.slug() == slug)
        .ok_or_else(|| ApiError::bad_request(format!("relatório desconhecido: '{slug}'")))?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let table = Reports::new(db, &clock).build(kind, q.from, q.to)?;
            Ok(ReportTableDto {
                title: table.title,
                headers: table.headers,
                rows: table.rows,
                summary: table.summary,
            })
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(dto))
}

// ---------- Conversores ----------

fn parse_customer_data(req: UpsertCustomerRequest) -> Result<CustomerData, ApiError> {
    let person_type = PersonType::parse(&req.person_type)
        .ok_or_else(|| ApiError::bad_request("tipo de pessoa inválido (use individual ou company)"))?;
    let address = match (req.street, req.neighborhood, req.city) {
        (Some(street), Some(neighborhood), Some(city)) => Some(
            Address::new(&street, &neighborhood, &city)
                .map_err(|err| ApiError::from(AppError::from(err)))?,
        ),
        _ => None,
    };
    Ok(CustomerData {
        person_type,
        name: req.name,
        document: req.document,
        phone: req.phone,
        whatsapp: req.whatsapp,
        address,
        notes: req.notes,
    })
}

fn customer_to_dto(c: &Customer, version: i64) -> CustomerDto {
    let d = c.data();
    CustomerDto {
        id: c.id(),
        person_type: d.person_type.as_str().to_owned(),
        name: d.name.clone(),
        document: d.document.clone(),
        phone: d.phone.clone(),
        whatsapp: d.whatsapp.clone(),
        street: d.address.as_ref().map(|a| a.street().to_owned()),
        neighborhood: d.address.as_ref().map(|a| a.neighborhood().to_owned()),
        city: d.address.as_ref().map(|a| a.city().to_owned()),
        notes: d.notes.clone(),
        active: c.is_active(),
        version,
    }
}

fn order_to_dto(o: &Order, version: i64) -> OrderDto {
    OrderDto {
        id: o.id(),
        customer_id: o.customer_id(),
        status: o.status().as_str().to_owned(),
        origin: o.origin().as_str().to_owned(),
        receive_mode: o.receive_mode().as_str().to_owned(),
        order_discount_cents: o.order_discount().cents(),
        notes: o.notes().to_owned(),
        items: o
            .items()
            .iter()
            .map(|i| OrderItemDto {
                id: i.id(),
                product_id: i.product_id(),
                quantity: i.quantity(),
                unit_price_cents: i.unit_price().cents(),
                discount_cents: i.discount().cents(),
            })
            .collect(),
        version,
        created_at: o.created_at(),
    }
}

fn deliverer_to_dto(d: &Deliverer, version: i64) -> DelivererDto {
    let data = d.data();
    DelivererDto {
        id: d.id(),
        name: data.name.clone(),
        phone: data.phone.clone(),
        document: data.document.clone(),
        notes: data.notes.clone(),
        active: d.is_active(),
        version,
    }
}

fn delivery_to_dto(d: &Delivery, version: i64) -> DeliveryDto {
    DeliveryDto {
        id: d.id(),
        order_id: d.order_id(),
        customer_id: d.customer_id(),
        status: d.status().as_str().to_owned(),
        contact_phone: d.contact_phone().to_owned(),
        fee_cents: d.fee().cents(),
        scheduled_for: d.scheduled_for(),
        completed_at: d.completed_at(),
        version,
    }
}

fn cash_account_to_dto(a: &CashAccount, version: i64) -> CashAccountDto {
    let d = a.data();
    CashAccountDto {
        id: a.id(),
        name: d.name.clone(),
        kind: d.kind.as_str().to_owned(),
        initial_balance_cents: a.initial_balance().cents(),
        active: a.is_active(),
        notes: d.notes.clone(),
        version,
    }
}

fn cash_category_to_dto(c: &CashCategory, version: i64) -> CashCategoryDto {
    CashCategoryDto {
        id: c.id(),
        name: c.name().to_owned(),
        kind: c.kind().as_str().to_owned(),
        active: c.is_active(),
        version,
    }
}

fn cash_movement_to_dto(m: &CashMovement) -> CashMovementDto {
    CashMovementDto {
        id: m.id(),
        account_id: m.account_id(),
        category_id: m.category_id(),
        kind: m.kind().as_str().to_owned(),
        direction: m.direction().as_str().to_owned(),
        amount_cents: m.amount().cents(),
        occurred_at: m.occurred_at(),
        description: m.description().to_owned(),
    }
}

// ---------- Emitente ----------

async fn get_issuer(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Option<IssuerDto>>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let issuer = IssuerService::new(db, &clock).get()?;
            match issuer {
                Some(i) => {
                    let version = auth_store::current_version_of(db.connection(), "issuer", i.id())?;
                    Ok(Some(issuer_to_dto(&i, version)))
                }
                None => Ok(None),
            }
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(dto))
}

async fn save_issuer(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<UpsertIssuerRequest>,
) -> Result<Json<IssuerDto>, ApiError> {
    auth.require_role(Role::Manager)?;
    let person_type = PersonType::parse(&req.person_type).ok_or_else(|| {
        ApiError::bad_request("person_type deve ser 'individual' ou 'company'")
    })?;
    let tax_regime = if req.tax_regime.trim().is_empty() {
        TaxRegime::Unspecified
    } else {
        TaxRegime::parse(&req.tax_regime).ok_or_else(|| {
            ApiError::bad_request("tax_regime inválido")
        })?
    };

    let data = IssuerData {
        person_type,
        legal_name: req.legal_name,
        trade_name: req.trade_name,
        document: req.document,
        state_registration: req.state_registration,
        municipal_registration: req.municipal_registration,
        street: req.street,
        complement: req.complement,
        neighborhood: req.neighborhood,
        city: req.city,
        state: req.state,
        postal_code: req.postal_code,
        phone: req.phone,
        whatsapp: req.whatsapp,
        email: req.email,
        website: req.website,
        logo_path: req.logo_path,
        contact_person: req.contact_person,
        notes: req.notes,
        tax_regime,
        main_cnae: req.main_cnae,
        certificate_path: req.certificate_path,
        nfce_csc_id: req.nfce_csc_id,
        nfce_csc: req.nfce_csc,
    };

    let pool = state.pool.clone();
    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let issuer = IssuerService::new(db, &clock).save(data)?;
            let version = auth_store::current_version_of(db.connection(), "issuer", issuer.id())?;
            Ok(issuer_to_dto(&issuer, version))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;
    Ok(Json(dto))
}

fn issuer_to_dto(i: &Issuer, version: i64) -> IssuerDto {
    let d = i.data();
    IssuerDto {
        id: i.id(),
        person_type: d.person_type.as_str().to_owned(),
        legal_name: d.legal_name.clone(),
        trade_name: d.trade_name.clone(),
        document: d.document.clone(),
        state_registration: d.state_registration.clone(),
        municipal_registration: d.municipal_registration.clone(),
        street: d.street.clone(),
        complement: d.complement.clone(),
        neighborhood: d.neighborhood.clone(),
        city: d.city.clone(),
        state: d.state.clone(),
        postal_code: d.postal_code.clone(),
        phone: d.phone.clone(),
        whatsapp: d.whatsapp.clone(),
        email: d.email.clone(),
        website: d.website.clone(),
        logo_path: d.logo_path.clone(),
        contact_person: d.contact_person.clone(),
        notes: d.notes.clone(),
        tax_regime: d.tax_regime.as_str().to_owned(),
        main_cnae: d.main_cnae.clone(),
        certificate_path: d.certificate_path.clone(),
        nfce_csc_id: d.nfce_csc_id.clone(),
        nfce_csc: d.nfce_csc.clone(),
        version,
    }
}
