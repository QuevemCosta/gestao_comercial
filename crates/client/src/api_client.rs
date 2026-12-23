//! Cliente HTTP/SSE assíncrono para comunicação com o `gestao_servidor` na rede local.
//!
//! - Envia automaticamente `Authorization: Bearer <token>` após o login.
//! - Envia `Idempotency-Key` (UUIDv7) em operações críticas de escrita para evitar duplicações.
//! - Mantém assinatura SSE (`GET /api/v1/events`) com reconexão automática para atualizar telas.

use std::time::Duration;

use gestao_comercial_protocol::{
    AccountBalanceDto, ApiErrorBody, AssignDeliveryRequest, BackupInfoDto, CancelReasonRequest,
    CashAccountDto, CashCategoryDto, CashFlowSummaryDto, CashMovementDto, CategoryDto,
    CompleteDeliveryRequest, CreateCashAccountRequest, CreateCashCategoryRequest,
    CreateDelivererRequest, CreateDeliveryRequest, CreateOrderRequest, CreateRentalRequest,
    CreateUserRequest, CustomerDto, DelivererDto, DeliveryDto, DeliveryPanelDto, HealthResponse,
    IssuerDto, LoginRequest, LoginResponse, OrderDto, PaymentDto, ProductDto,
    RecordCashMovementRequest, RecordTransferRequest, RegisterPaymentRequest, RentalDto,
    ReportTableDto, SaleDto, ServerEvent, SetActiveRequest, SetOrderItemsRequest,
    StockMovementDto, StockMovementRequest, UpdateUserRequest, UpsertCategoryRequest,
    UpsertCustomerRequest, UpsertIssuerRequest, UpsertProductRequest, UserDto,
};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::{Client, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;
use thiserror::Error;
use uuid::Uuid;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Estado da conexão em tempo real (SSE) com o servidor da loja.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    Offline,
    SessionExpired,
}

#[derive(Debug, Error)]
pub enum ApiClientError {
    #[error("sessão inválida ou expirada: {0}")]
    Unauthorized(String),
    #[error("permissão negada: {0}")]
    Forbidden(String),
    #[error("conflito de dados: {0}")]
    Conflict(String),
    #[error("{0}")]
    DomainRule(String),
    #[error("registro não encontrado: {0}")]
    NotFound(String),
    #[error("servidor indisponível ou erro de rede: {0}")]
    Network(String),
    #[error("erro do servidor ({status}): {message}")]
    Server { status: u16, message: String },
}

/// Cliente HTTP tipado e clonável para conversar com o `gestao_servidor`.
#[derive(Clone)]
pub struct ApiClient {
    base_url: String,
    http: Client,
    token: Option<String>,
}

impl ApiClient {
    pub fn new(base_url: impl Into<String>) -> Result<Self, ApiClientError> {
        let base_url = base_url.into().trim().trim_end_matches('/').to_owned();
        let http = Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Ok(Self {
            base_url,
            http,
            token: None,
        })
    }

    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    fn auth_headers(&self, idempotency_key: Option<&str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(token) = &self.token {
            if let Ok(val) = HeaderValue::from_str(&format!("Bearer {token}")) {
                headers.insert(AUTHORIZATION, val);
            }
        }
        if let Some(key) = idempotency_key {
            if let Ok(val) = HeaderValue::from_str(key) {
                headers.insert("idempotency-key", val);
            }
        }
        headers
    }

    async fn parse_response<T: DeserializeOwned>(resp: Response) -> Result<T, ApiClientError> {
        let status = resp.status();
        if status.is_success() {
            return resp
                .json::<T>()
                .await
                .map_err(|err| ApiClientError::Network(format!("resposta JSON inválida: {err}")));
        }
        Err(Self::parse_error(status, resp).await)
    }

    async fn parse_error(status: StatusCode, resp: Response) -> ApiClientError {
        let message = match resp.json::<ApiErrorBody>().await {
            Ok(body) => body.message,
            Err(_) => status
                .canonical_reason()
                .unwrap_or("erro inesperado")
                .to_owned(),
        };
        match status {
            StatusCode::UNAUTHORIZED => ApiClientError::Unauthorized(message),
            StatusCode::FORBIDDEN => ApiClientError::Forbidden(message),
            StatusCode::NOT_FOUND => ApiClientError::NotFound(message),
            StatusCode::CONFLICT => ApiClientError::Conflict(message),
            StatusCode::UNPROCESSABLE_ENTITY => ApiClientError::DomainRule(message),
            _ => ApiClientError::Server {
                status: status.as_u16(),
                message,
            },
        }
    }

    async fn post_json<Req: Serialize, Res: DeserializeOwned>(
        &self,
        path: &str,
        body: &Req,
        idempotency_key: Option<&str>,
    ) -> Result<Res, ApiClientError> {
        let resp = self
            .http
            .post(self.url(path))
            .headers(self.auth_headers(idempotency_key))
            .json(body)
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    // ---------- Saúde e Sessão ----------

    pub async fn health(&self) -> Result<HealthResponse, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/health"))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn login(
        &mut self,
        username: &str,
        password: &str,
        client_name: &str,
    ) -> Result<LoginResponse, ApiClientError> {
        let req = LoginRequest {
            username: username.to_owned(),
            password: password.to_owned(),
            client_name: client_name.to_owned(),
        };
        let res: LoginResponse = self.post_json("/api/v1/auth/login", &req, None).await?;
        self.token = Some(res.token.clone());
        Ok(res)
    }

    pub async fn logout(&mut self) -> Result<(), ApiClientError> {
        let resp = self
            .http
            .post(self.url("/api/v1/auth/logout"))
            .headers(self.auth_headers(None))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp.status(), resp).await);
        }
        self.token = None;
        Ok(())
    }

    // ---------- Usuários (Admin) ----------

    pub async fn list_users(&self) -> Result<Vec<UserDto>, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/users"))
            .headers(self.auth_headers(None))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn create_user(&self, req: &CreateUserRequest) -> Result<UserDto, ApiClientError> {
        self.post_json("/api/v1/users", req, None).await
    }

    pub async fn update_user(
        &self,
        id: Uuid,
        req: &UpdateUserRequest,
    ) -> Result<UserDto, ApiClientError> {
        let resp = self
            .http
            .put(self.url(&format!("/api/v1/users/{id}")))
            .headers(self.auth_headers(None))
            .json(req)
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn set_user_active(
        &self,
        id: Uuid,
        req: &SetActiveRequest,
    ) -> Result<UserDto, ApiClientError> {
        let resp = self
            .http
            .patch(self.url(&format!("/api/v1/users/{id}/active")))
            .headers(self.auth_headers(None))
            .json(req)
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    // ---------- Produtos e Estoque ----------

    pub async fn list_products(&self, text: Option<&str>) -> Result<Vec<ProductDto>, ApiClientError> {
        let mut req = self
            .http
            .get(self.url("/api/v1/products"))
            .headers(self.auth_headers(None));
        if let Some(q) = text {
            req = req.query(&[("text", q)]);
        }
        let resp = req
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn create_product(
        &self,
        req: &UpsertProductRequest,
    ) -> Result<ProductDto, ApiClientError> {
        let key = Uuid::now_v7().to_string();
        self.post_json("/api/v1/products", req, Some(&key)).await
    }

    pub async fn update_product(
        &self,
        id: Uuid,
        req: &UpsertProductRequest,
    ) -> Result<ProductDto, ApiClientError> {
        let resp = self
            .http
            .put(self.url(&format!("/api/v1/products/{id}")))
            .headers(self.auth_headers(None))
            .json(req)
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn register_stock_movement(
        &self,
        req: &StockMovementRequest,
        idempotency_key: Option<&str>,
    ) -> Result<StockMovementDto, ApiClientError> {
        let owned;
        let key = match idempotency_key {
            Some(k) => k,
            None => {
                owned = Uuid::now_v7().to_string();
                &owned
            }
        };
        self.post_json("/api/v1/stock/movements", req, Some(key))
            .await
    }

    // ---------- Pedidos, Vendas e Pagamentos ----------

    pub async fn create_order(
        &self,
        req: &CreateOrderRequest,
    ) -> Result<serde_json::Value, ApiClientError> {
        self.post_json("/api/v1/orders", req, None).await
    }

    pub async fn set_order_items(
        &self,
        order_id: Uuid,
        req: &SetOrderItemsRequest,
    ) -> Result<serde_json::Value, ApiClientError> {
        let resp = self
            .http
            .put(self.url(&format!("/api/v1/orders/{order_id}/items")))
            .headers(self.auth_headers(None))
            .json(req)
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn confirm_order(
        &self,
        order_id: Uuid,
        idempotency_key: Option<&str>,
    ) -> Result<SaleDto, ApiClientError> {
        let owned;
        let key = match idempotency_key {
            Some(k) => k,
            None => {
                owned = Uuid::now_v7().to_string();
                &owned
            }
        };
        let resp = self
            .http
            .post(self.url(&format!("/api/v1/orders/{order_id}/confirm")))
            .headers(self.auth_headers(Some(key)))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn cancel_sale(
        &self,
        sale_id: Uuid,
        reason: &str,
    ) -> Result<serde_json::Value, ApiClientError> {
        let req = CancelReasonRequest {
            reason: reason.to_owned(),
        };
        self.post_json(&format!("/api/v1/sales/{sale_id}/cancel"), &req, None)
            .await
    }

    pub async fn register_sale_payment(
        &self,
        sale_id: Uuid,
        req: &RegisterPaymentRequest,
        idempotency_key: Option<&str>,
    ) -> Result<PaymentDto, ApiClientError> {
        let owned;
        let key = match idempotency_key {
            Some(k) => k,
            None => {
                owned = Uuid::now_v7().to_string();
                &owned
            }
        };
        self.post_json(&format!("/api/v1/sales/{sale_id}/payments"), req, Some(key))
            .await
    }

    // ---------- Locações e Backups ----------

    pub async fn create_rental(
        &self,
        req: &CreateRentalRequest,
        idempotency_key: Option<&str>,
    ) -> Result<RentalDto, ApiClientError> {
        let owned;
        let key = match idempotency_key {
            Some(k) => k,
            None => {
                owned = Uuid::now_v7().to_string();
                &owned
            }
        };
        self.post_json("/api/v1/rentals", req, Some(key)).await
    }

    pub async fn list_backups(&self) -> Result<Vec<BackupInfoDto>, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/admin/backups"))
            .headers(self.auth_headers(None))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn create_backup(&self) -> Result<BackupInfoDto, ApiClientError> {
        let resp = self
            .http
            .post(self.url("/api/v1/admin/backups"))
            .headers(self.auth_headers(None))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    // ---------- Categorias, Clientes, Pedidos, Entregas, Caixa e Relatórios ----------

    pub async fn list_categories(&self, only_active: bool) -> Result<Vec<CategoryDto>, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/categories"))
            .headers(self.auth_headers(None))
            .query(&[("only_active", only_active)])
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn create_category(&self, req: &UpsertCategoryRequest) -> Result<CategoryDto, ApiClientError> {
        self.post_json("/api/v1/categories", req, None).await
    }

    pub async fn list_customers(&self, text: Option<&str>) -> Result<Vec<CustomerDto>, ApiClientError> {
        let mut req = self
            .http
            .get(self.url("/api/v1/customers"))
            .headers(self.auth_headers(None));
        if let Some(q) = text {
            req = req.query(&[("text", q)]);
        }
        let resp = req
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn create_customer(&self, req: &UpsertCustomerRequest) -> Result<CustomerDto, ApiClientError> {
        self.post_json("/api/v1/customers", req, None).await
    }

    pub async fn list_orders(&self) -> Result<Vec<OrderDto>, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/orders"))
            .headers(self.auth_headers(None))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn list_deliverers(&self, only_active: bool) -> Result<Vec<DelivererDto>, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/deliverers"))
            .headers(self.auth_headers(None))
            .query(&[("only_active", only_active)])
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn create_deliverer(&self, req: &CreateDelivererRequest) -> Result<DelivererDto, ApiClientError> {
        self.post_json("/api/v1/deliverers", req, None).await
    }

    pub async fn create_delivery(&self, req: &CreateDeliveryRequest) -> Result<DeliveryDto, ApiClientError> {
        let key = Uuid::now_v7().to_string();
        self.post_json("/api/v1/deliveries", req, Some(&key)).await
    }

    pub async fn assign_delivery(&self, id: Uuid, deliverer_id: Uuid) -> Result<(), ApiClientError> {
        let resp = self
            .http
            .post(self.url(&format!("/api/v1/deliveries/{id}/assign")))
            .headers(self.auth_headers(None))
            .json(&AssignDeliveryRequest { deliverer_id })
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp.status(), resp).await);
        }
        Ok(())
    }

    pub async fn complete_delivery(
        &self,
        id: Uuid,
        req: &CompleteDeliveryRequest,
    ) -> Result<DeliveryDto, ApiClientError> {
        self.post_json(&format!("/api/v1/deliveries/{id}/complete"), req, None).await
    }

    pub async fn delivery_panel(&self) -> Result<DeliveryPanelDto, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/deliveries/panel"))
            .headers(self.auth_headers(None))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn list_cash_accounts(&self) -> Result<Vec<CashAccountDto>, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/cash/accounts"))
            .headers(self.auth_headers(None))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn list_cash_balances(&self) -> Result<Vec<AccountBalanceDto>, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/cash/balances"))
            .headers(self.auth_headers(None))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn create_cash_account(&self, req: &CreateCashAccountRequest) -> Result<CashAccountDto, ApiClientError> {
        self.post_json("/api/v1/cash/accounts", req, None).await
    }

    pub async fn create_cash_category(&self, req: &CreateCashCategoryRequest) -> Result<CashCategoryDto, ApiClientError> {
        self.post_json("/api/v1/cash/categories", req, None).await
    }

    pub async fn record_cash_income(
        &self,
        req: &RecordCashMovementRequest,
        idempotency_key: Option<&str>,
    ) -> Result<CashMovementDto, ApiClientError> {
        let owned;
        let key = match idempotency_key {
            Some(k) => k,
            None => {
                owned = Uuid::now_v7().to_string();
                &owned
            }
        };
        self.post_json("/api/v1/cash/income", req, Some(key)).await
    }

    pub async fn record_cash_expense(
        &self,
        req: &RecordCashMovementRequest,
        idempotency_key: Option<&str>,
    ) -> Result<CashMovementDto, ApiClientError> {
        let owned;
        let key = match idempotency_key {
            Some(k) => k,
            None => {
                owned = Uuid::now_v7().to_string();
                &owned
            }
        };
        self.post_json("/api/v1/cash/expense", req, Some(key)).await
    }

    pub async fn record_cash_transfer(
        &self,
        req: &RecordTransferRequest,
        idempotency_key: Option<&str>,
    ) -> Result<Vec<CashMovementDto>, ApiClientError> {
        let owned;
        let key = match idempotency_key {
            Some(k) => k,
            None => {
                owned = Uuid::now_v7().to_string();
                &owned
            }
        };
        self.post_json("/api/v1/cash/transfer", req, Some(key)).await
    }

    pub async fn cash_flow_summary(
        &self,
        from: &str,
        to: &str,
        granularity: i32,
    ) -> Result<CashFlowSummaryDto, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/cash/summary"))
            .headers(self.auth_headers(None))
            .query(&[("from", from), ("to", to), ("granularity", &granularity.to_string())])
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn build_report(
        &self,
        slug: &str,
        from: &str,
        to: &str,
    ) -> Result<ReportTableDto, ApiClientError> {
        let resp = self
            .http
            .get(self.url(&format!("/api/v1/reports/{slug}")))
            .headers(self.auth_headers(None))
            .query(&[("from", from), ("to", to)])
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    // ---------- Emitente ----------

    pub async fn get_issuer(&self) -> Result<Option<IssuerDto>, ApiClientError> {
        let resp = self
            .http
            .get(self.url("/api/v1/issuer"))
            .headers(self.auth_headers(None))
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    pub async fn save_issuer(&self, req: &UpsertIssuerRequest) -> Result<IssuerDto, ApiClientError> {
        let key = Uuid::now_v7().to_string();
        let resp = self
            .http
            .put(self.url("/api/v1/issuer"))
            .headers(self.auth_headers(Some(&key)))
            .json(req)
            .send()
            .await
            .map_err(|err| ApiClientError::Network(err.to_string()))?;
        Self::parse_response(resp).await
    }

    // ---------- Assinatura SSE ----------

    /// Conecta ao stream `GET /api/v1/events` e entrega cada `ServerEvent` recebido ao callback.
    /// Em caso de queda de rede, reconecta automaticamente com backoff progressivo.
    pub async fn listen_events<F>(&self, on_event: F)
    where
        F: FnMut(ServerEvent) + Send + 'static,
    {
        self.listen_events_with_status(on_event, |_| {}).await;
    }

    /// Conecta ao stream `GET /api/v1/events`, entregando eventos e mudanças de estado de conexão
    /// (`Connected`, `Offline`, `SessionExpired`).
    pub async fn listen_events_with_status<F, S>(&self, mut on_event: F, mut on_status: S)
    where
        F: FnMut(ServerEvent) + Send + 'static,
        S: FnMut(ConnectionState) + Send + 'static,
    {
        let sse_client = match Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
        {
            Ok(client) => client,
            Err(_) => {
                on_status(ConnectionState::Offline);
                return;
            }
        };
        let mut backoff = Duration::from_secs(2);
        let mut last_state: Option<ConnectionState> = None;

        let mut report_state = |state: ConnectionState| {
            if last_state != Some(state) {
                last_state = Some(state);
                on_status(state);
            }
        };

        // O servidor envia keep-alive a cada 15s; se passar de 25s sem nenhum byte,
        // consideramos a conexão perdida (ex.: queda abrupta de rede).
        const SSE_READ_TIMEOUT: Duration = Duration::from_secs(25);

        loop {
            let resp = sse_client
                .get(self.url("/api/v1/events"))
                .headers(self.auth_headers(None))
                .send()
                .await;

            match resp {
                Ok(mut response) if response.status().is_success() => {
                    backoff = Duration::from_secs(2);
                    report_state(ConnectionState::Connected);
                    let mut buffer = String::new();
                    loop {
                        match tokio::time::timeout(SSE_READ_TIMEOUT, response.chunk()).await {
                            Ok(Ok(Some(chunk))) => {
                                if let Ok(text) = std::str::from_utf8(&chunk) {
                                    buffer.push_str(text);
                                    while let Some(pos) = buffer.find('\n') {
                                        let line = buffer[..pos].trim().to_owned();
                                        buffer.drain(..=pos);
                                        if let Some(data) = line.strip_prefix("data:") {
                                            if let Ok(event) =
                                                serde_json::from_str::<ServerEvent>(data.trim())
                                            {
                                                on_event(event);
                                            }
                                        }
                                    }
                                }
                            }
                            Ok(Ok(None)) => {
                                tracing::warn!("stream SSE encerrado pelo servidor");
                                break;
                            }
                            Ok(Err(err)) => {
                                tracing::warn!(error = %err, "erro ao ler stream SSE");
                                break;
                            }
                            Err(_) => {
                                tracing::warn!("tempo limite aguardando keep-alive do servidor (SSE)");
                                break;
                            }
                        }
                    }
                    report_state(ConnectionState::Offline);
                }
                Ok(response) if response.status() == StatusCode::UNAUTHORIZED => {
                    tracing::warn!("sessão expirada no stream SSE; encerrando escuta");
                    report_state(ConnectionState::SessionExpired);
                    return;
                }
                Ok(response) => {
                    tracing::warn!(status = %response.status(), "servidor retornou erro no stream SSE");
                    report_state(ConnectionState::Offline);
                }
                Err(err) => {
                    tracing::warn!(error = %err, "servidor indisponível ao conectar no stream SSE");
                    report_state(ConnectionState::Offline);
                }
            }

            tokio::time::sleep(backoff).await;
            backoff = (backoff + Duration::from_secs(1)).min(Duration::from_secs(5));
        }
    }
}
