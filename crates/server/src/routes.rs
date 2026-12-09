use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::Response;
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use chrono::Local;
use gestao_comercial_core::application::catalog::Catalog;
use gestao_comercial_core::application::clock::SystemClock;
use gestao_comercial_core::application::error::AppError;
use gestao_comercial_core::application::orders::{OrderItemInput, Orders};
use gestao_comercial_core::application::rentals::{RentalLineInput, Rentals};
use gestao_comercial_core::application::sales::Sales;
use gestao_comercial_core::application::stock::StockControl;
use gestao_comercial_core::domain::customer::Address;
use gestao_comercial_core::domain::order::{OrderOrigin, ReceiveMode};
use gestao_comercial_core::domain::payment::PaymentMethod;
use gestao_comercial_core::domain::product::{Product, ProductData};
use gestao_comercial_core::domain::repositories::{ProductFilter, SaleFilter};
use gestao_comercial_core::domain::user::User;
use gestao_comercial_core::domain::value_objects::Money;
use gestao_comercial_core::infrastructure::{auth_store, backup, migrations};
use gestao_comercial_protocol::{
    BackupInfoDto, CancelReasonRequest, ChangePasswordRequest, CreateOrderRequest,
    CreateRentalRequest, CreateUserRequest, HealthResponse, LoginRequest, LoginResponse,
    PaymentDto, ProductDto, RegisterPaymentRequest, RentalDto, Role, SaleDto, ServerEvent,
    SetActiveRequest, SetOrderItemsRequest, StockMovementDto, StockMovementRequest,
    UpdateUserRequest, UpsertProductRequest, UserDto,
};
use serde::Deserialize;
use tokio_stream::wrappers::ReceiverStream;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::idempotency::{extract_idempotency_key, run_idempotent_write};
use crate::AppState;

pub fn api_router() -> Router<AppState> {
    Router::new()
        // Saúde e Autenticação
        .route("/api/v1/health", get(health))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/me", get(me))
        .route("/api/v1/auth/change-password", post(change_password))
        // Eventos em tempo real (SSE)
        .route("/api/v1/events", get(events_sse))
        // Usuários (Admin)
        .route("/api/v1/users", get(list_users).post(create_user))
        .route("/api/v1/users/:id", put(update_user))
        .route("/api/v1/users/:id/active", patch(set_user_active))
        // Produtos e Estoque
        .route("/api/v1/products", get(list_products).post(create_product))
        .route("/api/v1/products/:id", put(update_product))
        .route("/api/v1/stock/movements", post(register_stock_movement))
        // Pedidos, Vendas e Pagamentos
        .route("/api/v1/orders", post(create_order))
        .route("/api/v1/orders/:id/items", put(set_order_items))
        .route("/api/v1/orders/:id/confirm", post(confirm_order))
        .route("/api/v1/sales", get(list_sales))
        .route("/api/v1/sales/:id/complete", post(complete_sale))
        .route("/api/v1/sales/:id/cancel", post(cancel_sale))
        .route("/api/v1/sales/:id/payments", post(register_sale_payment))
        // Locações
        .route("/api/v1/rentals", post(create_rental))
        .route("/api/v1/rentals/:id/cancel", post(cancel_rental))
        .route("/api/v1/rentals/:id/payments", post(register_rental_payment))
        // Backups (Admin)
        .route("/api/v1/admin/backups", get(list_backups).post(create_backup))
        .merge(crate::routes_extended::extended_router())
}

// ---------- Saúde ----------

async fn health(State(state): State<AppState>) -> Result<Json<HealthResponse>, ApiError> {
    let pool = state.pool.clone();
    let schema_version = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            migrations::current_version(db.connection())
                .map_err(|err| AppError::Storage(err.to_string()))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    Ok(Json(HealthResponse {
        status: "ok".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        schema_version,
        server_time: Local::now().naive_local(),
    }))
}

// ---------- Autenticação ----------

async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, ApiError> {
    let rate_key = req.username.trim().to_lowercase();
    if let Some(retry_secs) = state.login_limiter.check_blocked(&rate_key) {
        return Err(ApiError::too_many_requests(format!(
            "muitas tentativas de login falhas; aguarde {retry_secs} segundos antes de tentar novamente"
        )));
    }

    let pool = state.pool.clone();
    let now = Local::now().naive_local();

    let outcome = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let (user, token) = auth_store::login(
                db.connection_mut(),
                &req.username,
                &req.password,
                &req.client_name,
                now,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                user.id(),
                "login",
                "sessao",
                Some(user.id()),
                &format!("cliente={}", req.client_name.trim()),
                now,
            )?;
            Ok((user, token))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?;

    let (user, token) = match outcome {
        Ok(pair) => {
            state.login_limiter.record_success(&rate_key);
            pair
        }
        Err(AppError::Conflict(msg)) => {
            state.login_limiter.record_failure(&rate_key);
            return Err(ApiError::unauthorized(msg));
        }
        Err(other) => return Err(ApiError::from(other)),
    };

    Ok(Json(LoginResponse {
        token,
        user: user_to_dto(&user),
    }))
}

async fn logout(State(state): State<AppState>, auth: AuthUser) -> Result<StatusCode, ApiError> {
    let pool = state.pool.clone();
    let now = Local::now().naive_local();
    let token = auth.raw_token;
    let user_id = auth.actor.user_id;

    tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            auth_store::logout(db.connection_mut(), &token, now)?;
            auth_store::record_user_audit(
                db.connection(),
                user_id,
                "logout",
                "sessao",
                Some(user_id),
                "encerramento de sessão",
                now,
            )?;
            Ok(())
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    Ok(StatusCode::NO_CONTENT)
}

async fn me(State(state): State<AppState>, auth: AuthUser) -> Result<Json<UserDto>, ApiError> {
    let pool = state.pool.clone();
    let user_id = auth.actor.user_id;

    let user = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            auth_store::find_user_by_id(db.connection(), user_id)?
                .ok_or(AppError::NotFound("usuário"))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    Ok(Json(user_to_dto(&user)))
}

async fn change_password(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<ChangePasswordRequest>,
) -> Result<StatusCode, ApiError> {
    let pool = state.pool.clone();
    let user_id = auth.actor.user_id;
    let current_token = auth.raw_token;
    let now = Local::now().naive_local();

    tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            auth_store::change_password_keep_session(
                db.connection_mut(),
                user_id,
                &req.current_password,
                &req.new_password,
                Some(&current_token),
                now,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                user_id,
                "troca_senha",
                "usuario",
                Some(user_id),
                "senha atualizada e demais sessões revogadas",
                now,
            )?;
            Ok(())
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    Ok(StatusCode::NO_CONTENT)
}

// ---------- SSE (Eventos em Tempo Real) ----------

async fn events_sse(
    State(state): State<AppState>,
    _auth: AuthUser,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let mut rx = state.events.subscribe();
    let mut shutdown = state.shutdown.subscribe();
    let (tx, mpsc_rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(32);

    tokio::spawn(async move {
        loop {
            if *shutdown.borrow() {
                break;
            }
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                _ = tx.closed() => {
                    break;
                }
                msg = rx.recv() => match msg {
                    Ok(event) => {
                        if let Ok(json) = serde_json::to_string(&event) {
                            let sse_event = Event::default().event("update").data(json);
                            if tx.send(Ok(sse_event)).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    });

    let stream = ReceiverStream::new(mpsc_rx);
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    )
}

// ---------- Usuários (Admin) ----------

async fn list_users(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<UserDto>>, ApiError> {
    auth.require_role(Role::Admin)?;
    let pool = state.pool.clone();
    let users = tokio::task::spawn_blocking(move || {
        pool.read(|db| auth_store::list_users(db.connection()))
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    Ok(Json(users.iter().map(user_to_dto).collect()))
}

async fn create_user(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateUserRequest>,
) -> Result<(StatusCode, Json<UserDto>), ApiError> {
    auth.require_role(Role::Admin)?;
    let pool = state.pool.clone();
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    let user = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let user = auth_store::create_user(
                db.connection_mut(),
                &req.username,
                &req.full_name,
                &req.password,
                req.role,
                now,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "criar_usuario",
                "usuario",
                Some(user.id()),
                &format!("username={}; role={}", user.username(), user.role().as_str()),
                now,
            )?;
            Ok(user)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    let _ = state.events.send(ServerEvent::UserChanged { user_id: user.id() });
    Ok((StatusCode::CREATED, Json(user_to_dto(&user))))
}

async fn set_user_active(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<SetActiveRequest>,
) -> Result<Json<UserDto>, ApiError> {
    auth.require_role(Role::Admin)?;
    if id == auth.actor.user_id && !req.active {
        return Err(ApiError::conflict(
            "não é possível desativar o próprio usuário administrador em uso",
        ));
    }
    let pool = state.pool.clone();
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    let user = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let user = auth_store::set_user_active(
                db.connection_mut(),
                id,
                req.active,
                req.expected_version,
                now,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                if req.active { "ativar_usuario" } else { "desativar_usuario" },
                "usuario",
                Some(id),
                &format!("username={}", user.username()),
                now,
            )?;
            Ok(user)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    let _ = state.events.send(ServerEvent::UserChanged { user_id: user.id() });
    Ok(Json(user_to_dto(&user)))
}

async fn update_user(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateUserRequest>,
) -> Result<Json<UserDto>, ApiError> {
    auth.require_role(Role::Admin)?;
    if id == auth.actor.user_id && req.role != Role::Admin {
        return Err(ApiError::conflict(
            "não é possível alterar o perfil do próprio usuário administrador em uso",
        ));
    }
    let pool = state.pool.clone();
    let actor_id = auth.actor.user_id;
    let keep_token = (id == actor_id).then(|| auth.raw_token.clone());
    let now = Local::now().naive_local();
    let password_changed = req
        .new_password
        .as_deref()
        .map(str::trim)
        .is_some_and(|pw| !pw.is_empty());

    let user = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let user = auth_store::update_user(
                db.connection_mut(),
                id,
                &req.full_name,
                req.role,
                req.new_password.as_deref(),
                keep_token.as_deref(),
                req.expected_version,
                now,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "atualizar_usuario",
                "usuario",
                Some(id),
                &format!(
                    "username={}; role={}; password_changed={password_changed}",
                    user.username(),
                    user.role().as_str()
                ),
                now,
            )?;
            Ok(user)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    let _ = state.events.send(ServerEvent::UserChanged { user_id: user.id() });
    Ok(Json(user_to_dto(&user)))
}

// ---------- Produtos e Estoque ----------

#[derive(Debug, Deserialize, Default)]
struct ProductQuery {
    text: Option<String>,
    #[serde(default)]
    include_inactive: bool,
}

async fn list_products(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(query): Query<ProductQuery>,
) -> Result<Json<Vec<ProductDto>>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();

    let items = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let filter = ProductFilter {
                text: query.text,
                include_inactive: query.include_inactive,
                ..ProductFilter::default()
            };
            let products = Catalog::new(db, &clock).search_products(&filter)?;
            let mut result = Vec::with_capacity(products.len());
            for product in &products {
                let version = auth_store::current_version_of(db.connection(), "products", product.id())?;
                result.push(product_to_dto(product, version));
            }
            Ok(result)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    Ok(Json(items))
}

async fn create_product(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Json(req): Json<UpsertProductRequest>,
) -> Result<Response, ApiError> {
    auth.require_role(Role::Manager)?;
    let key = extract_idempotency_key(&headers);
    let actor_id = auth.actor.user_id;

    run_idempotent_write(
        &state,
        actor_id,
        key,
        "POST /api/v1/products",
        StatusCode::CREATED,
        move |db| {
            let clock = SystemClock;
            let data = ProductData {
                sku: req.sku,
                name: req.name,
                description: req.description,
                category_id: req.category_id,
                purchase_price: Money::from_cents(req.purchase_price_cents),
                sale_price: Money::from_cents(req.sale_price_cents),
                min_stock: req.min_stock,
                unit: req.unit,
            };
            let product = Catalog::new(db, &clock).create_product(data)?;
            let version = auth_store::current_version_of(db.connection(), "products", product.id())?;
            Ok((product_to_dto(&product, version), vec![ServerEvent::CatalogChanged]))
        },
    )
    .await
}

async fn update_product(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<UpsertProductRequest>,
) -> Result<Json<ProductDto>, ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    let dto = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            if let Some(expected) = req.expected_version {
                auth_store::ensure_version(db.connection(), "products", id, expected)?;
            }
            let clock = SystemClock;
            let data = ProductData {
                sku: req.sku,
                name: req.name,
                description: req.description,
                category_id: req.category_id,
                purchase_price: Money::from_cents(req.purchase_price_cents),
                sale_price: Money::from_cents(req.sale_price_cents),
                min_stock: req.min_stock,
                unit: req.unit,
            };
            let product = Catalog::new(db, &clock).update_product(id, data)?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "atualizar_produto",
                "produto",
                Some(id),
                &format!("sku={}", product.data().sku),
                now,
            )?;
            let version = auth_store::current_version_of(db.connection(), "products", id)?;
            Ok(product_to_dto(&product, version))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    let _ = state.events.send(ServerEvent::CatalogChanged);
    Ok(Json(dto))
}

async fn register_stock_movement(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Json(req): Json<StockMovementRequest>,
) -> Result<Response, ApiError> {
    auth.require_role(Role::Manager)?;
    let key = extract_idempotency_key(&headers);
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    run_idempotent_write(
        &state,
        actor_id,
        key,
        "POST /api/v1/stock/movements",
        StatusCode::CREATED,
        move |db| {
            let clock = SystemClock;
            let movement = match req.kind.as_str() {
                "entry" => StockControl::new(db, &clock)
                    .register_entry(req.product_id, req.quantity, &req.reason)?,
                "exit" => StockControl::new(db, &clock)
                    .register_exit(req.product_id, req.quantity, &req.reason)?,
                "adjust" => StockControl::new(db, &clock)
                    .adjust_stock(req.product_id, req.quantity, &req.reason)?,
                other => {
                    return Err(AppError::Conflict(format!(
                        "tipo de movimentação inválido: '{other}' (use entry, exit ou adjust)"
                    )));
                }
            };
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "movimentacao_estoque",
                "produto",
                Some(req.product_id),
                &format!("kind={}; delta={}; motivo={}", movement.kind().as_str(), movement.delta(), movement.reason()),
                now,
            )?;
            let dto = StockMovementDto {
                id: movement.id(),
                product_id: movement.product_id(),
                kind: movement.kind().as_str().to_owned(),
                delta: movement.delta(),
                balance_after: movement.balance_after(),
                reason: movement.reason().to_owned(),
                occurred_at: movement.occurred_at(),
            };
            Ok((
                dto,
                vec![ServerEvent::StockChanged {
                    product_ids: vec![req.product_id],
                }],
            ))
        },
    )
    .await
}

// ---------- Pedidos, Vendas e Pagamentos ----------

async fn create_order(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateOrderRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    auth.require_role(Role::Operator)?;
    let origin = OrderOrigin::parse(&req.origin)
        .ok_or_else(|| ApiError::bad_request("origem de pedido inválida"))?;
    let receive_mode = ReceiveMode::parse(&req.receive_mode)
        .ok_or_else(|| ApiError::bad_request("modalidade de recebimento inválida"))?;
    let address = match (
        req.delivery_street,
        req.delivery_neighborhood,
        req.delivery_city,
    ) {
        (Some(street), Some(neighborhood), Some(city)) => {
            Some(Address::new(&street, &neighborhood, &city).map_err(|err| ApiError::from(AppError::from(err)))?)
        }
        _ => None,
    };

    let pool = state.pool.clone();
    let (order_id, version) = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let order = Orders::new(db, &clock).create(req.customer_id, origin, receive_mode, address)?;
            let version = auth_store::current_version_of(db.connection(), "orders", order.id())?;
            Ok((order.id(), version))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    let _ = state.events.send(ServerEvent::OrderChanged { order_id });
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({ "id": order_id, "version": version })),
    ))
}

async fn set_order_items(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(order_id): Path<Uuid>,
    Json(req): Json<SetOrderItemsRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();

    let version = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            if let Some(expected) = req.expected_version {
                auth_store::ensure_version(db.connection(), "orders", order_id, expected)?;
            }
            let clock = SystemClock;
            let inputs: Vec<OrderItemInput> = req
                .items
                .into_iter()
                .map(|item| OrderItemInput {
                    product_id: item.product_id,
                    quantity: item.quantity,
                    unit_price: Money::from_cents(item.unit_price_cents),
                    discount: Money::from_cents(item.discount_cents),
                })
                .collect();
            Orders::new(db, &clock).set_items(order_id, inputs)?;
            auth_store::current_version_of(db.connection(), "orders", order_id)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    let _ = state.events.send(ServerEvent::OrderChanged { order_id });
    Ok(Json(serde_json::json!({ "id": order_id, "version": version })))
}

async fn confirm_order(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(order_id): Path<Uuid>,
) -> Result<Response, ApiError> {
    auth.require_role(Role::Operator)?;
    let key = extract_idempotency_key(&headers);
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    run_idempotent_write(
        &state,
        actor_id,
        key,
        "POST /api/v1/orders/:id/confirm",
        StatusCode::CREATED,
        move |db| {
            let clock = SystemClock;
            let sale = Sales::new(db, &clock).confirm_order(order_id)?;
            let product_ids: Vec<Uuid> = sale.items().iter().map(|item| item.product_id()).collect();
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "confirmar_venda",
                "venda",
                Some(sale.id()),
                &format!("numero={}; pedido={order_id}", sale.number()),
                now,
            )?;
            let total = sale.total()?;
            let version = auth_store::current_version_of(db.connection(), "sales", sale.id())?;
            let dto = SaleDto {
                id: sale.id(),
                number: sale.number().to_owned(),
                order_id: sale.order_id(),
                customer_id: sale.customer_id(),
                status: sale.status().as_str().to_owned(),
                total_cents: total.cents(),
                received_cents: 0,
                balance_cents: total.cents(),
                version,
                created_at: sale.created_at(),
            };
            Ok((
                dto,
                vec![
                    ServerEvent::StockChanged { product_ids },
                    ServerEvent::OrderChanged { order_id },
                    ServerEvent::SaleChanged { sale_id: sale.id() },
                ],
            ))
        },
    )
    .await
}

async fn list_sales(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<SaleDto>>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();

    let sales = tokio::task::spawn_blocking(move || {
        pool.read(|db| {
            let clock = SystemClock;
            let summaries = Sales::new(db, &clock).list_summaries(&SaleFilter::default())?;
            let mut result = Vec::with_capacity(summaries.len());
            for summary in summaries {
                let version = auth_store::current_version_of(db.connection(), "sales", summary.sale.id())?;
                result.push(SaleDto {
                    id: summary.sale.id(),
                    number: summary.sale.number().to_owned(),
                    order_id: summary.sale.order_id(),
                    customer_id: summary.sale.customer_id(),
                    status: summary.sale.status().as_str().to_owned(),
                    total_cents: summary.total.cents(),
                    received_cents: summary.received.cents(),
                    balance_cents: summary.balance.cents(),
                    version,
                    created_at: summary.sale.created_at(),
                });
            }
            Ok(result)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    Ok(Json(sales))
}

async fn complete_sale(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(sale_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    auth.require_role(Role::Operator)?;
    let pool = state.pool.clone();
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    let sale = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let sale = Sales::new(db, &clock).complete(sale_id)?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "concluir_venda",
                "venda",
                Some(sale_id),
                &format!("numero={}", sale.number()),
                now,
            )?;
            Ok(sale)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    let _ = state.events.send(ServerEvent::SaleChanged { sale_id });
    Ok(Json(serde_json::json!({
        "id": sale.id(),
        "status": sale.status().as_str(),
    })))
}

async fn cancel_sale(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(sale_id): Path<Uuid>,
    Json(req): Json<CancelReasonRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    // Regra RBAC: somente Gerente ou Admin pode cancelar vendas.
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    let (cancellation, product_ids) = tokio::task::spawn_blocking(move || {
        pool.write_as(actor_id, |db| {
            let clock = SystemClock;
            let cancellation = Sales::new(db, &clock).cancel(sale_id, &req.reason)?;
            let product_ids: Vec<Uuid> = cancellation
                .sale
                .items()
                .iter()
                .map(|item| item.product_id())
                .collect();
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "cancelar_venda",
                "venda",
                Some(sale_id),
                &format!("numero={}; motivo={}", cancellation.sale.number(), req.reason.trim()),
                now,
            )?;
            Ok((cancellation, product_ids))
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    let _ = state.events.send(ServerEvent::StockChanged { product_ids });
    let _ = state.events.send(ServerEvent::SaleChanged { sale_id });
    Ok(Json(serde_json::json!({
        "id": cancellation.sale.id(),
        "status": cancellation.sale.status().as_str(),
        "received_cents": cancellation.received.cents(),
    })))
}

async fn register_sale_payment(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(sale_id): Path<Uuid>,
    Json(req): Json<RegisterPaymentRequest>,
) -> Result<Response, ApiError> {
    auth.require_role(Role::Operator)?;
    let method = PaymentMethod::parse(&req.method)
        .ok_or_else(|| ApiError::bad_request("forma de pagamento inválida"))?;
    let key = extract_idempotency_key(&headers);
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    run_idempotent_write(
        &state,
        actor_id,
        key,
        "POST /api/v1/sales/:id/payments",
        StatusCode::CREATED,
        move |db| {
            let clock = SystemClock;
            let payment = Sales::new(db, &clock).register_payment_in_account(
                sale_id,
                method,
                Money::from_cents(req.amount_cents),
                &req.notes,
                req.account_id,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "pagamento_venda",
                "venda",
                Some(sale_id),
                &format!("valor_centavos={}; forma={}", payment.amount().cents(), payment.method().as_str()),
                now,
            )?;
            let dto = PaymentDto {
                id: payment.id(),
                method: payment.method().as_str().to_owned(),
                amount_cents: payment.amount().cents(),
                paid_at: payment.paid_at(),
                notes: payment.notes().to_owned(),
            };
            Ok((
                dto,
                vec![
                    ServerEvent::SaleChanged { sale_id },
                    ServerEvent::CashFlowChanged,
                ],
            ))
        },
    )
    .await
}

// ---------- Locações ----------

async fn create_rental(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Json(req): Json<CreateRentalRequest>,
) -> Result<Response, ApiError> {
    auth.require_role(Role::Operator)?;
    let key = extract_idempotency_key(&headers);
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    run_idempotent_write(
        &state,
        actor_id,
        key,
        "POST /api/v1/rentals",
        StatusCode::CREATED,
        move |db| {
            let clock = SystemClock;
            let inputs: Vec<RentalLineInput> = req
                .lines
                .into_iter()
                .map(|line| RentalLineInput {
                    rental_item_id: line.rental_item_id,
                    quantity: line.quantity,
                    unit_price: Money::from_cents(line.unit_price_cents),
                })
                .collect();
            let rental = Rentals::new(db, &clock).create(
                req.customer_id,
                req.pickup_at,
                req.expected_return_at,
                Money::from_cents(req.discount_cents),
                inputs,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "criar_locacao",
                "locacao",
                Some(rental.id()),
                &format!("numero={}", rental.number()),
                now,
            )?;
            let total = rental.total()?;
            let version = auth_store::current_version_of(db.connection(), "rentals", rental.id())?;
            let dto = RentalDto {
                id: rental.id(),
                number: rental.number().to_owned(),
                customer_id: rental.customer_id(),
                status: rental.status().as_str().to_owned(),
                pickup_at: rental.period().start(),
                expected_return_at: rental.period().end(),
                total_cents: total.cents(),
                version,
            };
            Ok((dto, vec![ServerEvent::RentalChanged { rental_id: rental.id() }]))
        },
    )
    .await
}

async fn cancel_rental(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(rental_id): Path<Uuid>,
    Json(req): Json<CancelReasonRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    auth.require_role(Role::Manager)?;
    let pool = state.pool.clone();
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    let rental = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let clock = SystemClock;
            let rental = Rentals::new(db, &clock).cancel(rental_id, &req.reason)?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "cancelar_locacao",
                "locacao",
                Some(rental_id),
                &format!("numero={}; motivo={}", rental.number(), req.reason.trim()),
                now,
            )?;
            Ok(rental)
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    let _ = state.events.send(ServerEvent::RentalChanged { rental_id });
    Ok(Json(serde_json::json!({
        "id": rental.id(),
        "status": rental.status().as_str(),
    })))
}

async fn register_rental_payment(
    State(state): State<AppState>,
    auth: AuthUser,
    headers: HeaderMap,
    Path(rental_id): Path<Uuid>,
    Json(req): Json<RegisterPaymentRequest>,
) -> Result<Response, ApiError> {
    auth.require_role(Role::Operator)?;
    let method = PaymentMethod::parse(&req.method)
        .ok_or_else(|| ApiError::bad_request("forma de pagamento inválida"))?;
    let key = extract_idempotency_key(&headers);
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    run_idempotent_write(
        &state,
        actor_id,
        key,
        "POST /api/v1/rentals/:id/payments",
        StatusCode::CREATED,
        move |db| {
            let clock = SystemClock;
            let payment = Rentals::new(db, &clock).register_payment_in_account(
                rental_id,
                method,
                Money::from_cents(req.amount_cents),
                &req.notes,
                req.account_id,
            )?;
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "pagamento_locacao",
                "locacao",
                Some(rental_id),
                &format!("valor_centavos={}; forma={}", payment.amount().cents(), payment.method().as_str()),
                now,
            )?;
            let dto = PaymentDto {
                id: payment.id(),
                method: payment.method().as_str().to_owned(),
                amount_cents: payment.amount().cents(),
                paid_at: payment.paid_at(),
                notes: payment.notes().to_owned(),
            };
            Ok((
                dto,
                vec![
                    ServerEvent::RentalChanged { rental_id },
                    ServerEvent::CashFlowChanged,
                ],
            ))
        },
    )
    .await
}

// ---------- Backups (Admin) ----------

async fn list_backups(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<Json<Vec<BackupInfoDto>>, ApiError> {
    auth.require_role(Role::Admin)?;
    let dir = state.backup_dir.clone();
    let files = tokio::task::spawn_blocking(move || {
        backup::list_backups(&dir).map_err(|err| AppError::Storage(err.to_string()))
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    let list = files
        .into_iter()
        .filter_map(|path| {
            path.file_name()
                .map(|name| BackupInfoDto {
                    file_name: name.to_string_lossy().into_owned(),
                })
        })
        .collect();
    Ok(Json(list))
}

async fn create_backup(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Result<(StatusCode, Json<BackupInfoDto>), ApiError> {
    auth.require_role(Role::Admin)?;
    let pool = state.pool.clone();
    let dir = state.backup_dir.clone();
    let actor_id = auth.actor.user_id;
    let now = Local::now().naive_local();

    let created = tokio::task::spawn_blocking(move || {
        pool.write(|db| {
            let path = backup::create_backup(db.connection(), &dir, now)
                .map_err(|err| AppError::Storage(err.to_string()))?;
            let file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            auth_store::record_user_audit(
                db.connection(),
                actor_id,
                "criar_backup",
                "sistema",
                None,
                &format!("arquivo={file_name}"),
                now,
            )?;
            Ok(BackupInfoDto { file_name })
        })
    })
    .await
    .map_err(|err| ApiError::internal(err.to_string()))?
    .map_err(ApiError::from)?;

    Ok((StatusCode::CREATED, Json(created)))
}

// ---------- Conversores DTO ----------

fn user_to_dto(user: &User) -> UserDto {
    UserDto {
        id: user.id(),
        username: user.username().to_owned(),
        full_name: user.full_name().to_owned(),
        role: user.role(),
        active: user.is_active(),
        version: user.version(),
        created_at: user.created_at(),
        updated_at: user.updated_at(),
    }
}

fn product_to_dto(product: &Product, version: i64) -> ProductDto {
    let data = product.data();
    ProductDto {
        id: product.id(),
        sku: data.sku.clone(),
        name: data.name.clone(),
        description: data.description.clone(),
        category_id: data.category_id,
        purchase_price_cents: data.purchase_price.cents(),
        sale_price_cents: data.sale_price.cents(),
        stock_quantity: product.stock(),
        min_stock: data.min_stock,
        unit: data.unit.clone(),
        active: product.is_active(),
        version,
    }
}
