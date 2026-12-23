#![deny(unsafe_code)]

//! Contratos compartilhados entre o servidor (`gestao_servidor`) e o cliente (`gestao_comercial`):
//! papéis de acesso (RBAC), eventos SSE e DTOs da API HTTP/JSON.

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Perfil de acesso do usuário no modo multi-usuário.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Admin,
    Manager,
    Operator,
}

impl Role {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Manager => "manager",
            Self::Operator => "operator",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Admin => "Administrador",
            Self::Manager => "Gerente",
            Self::Operator => "Operador",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "admin" => Some(Self::Admin),
            "manager" => Some(Self::Manager),
            "operator" => Some(Self::Operator),
            _ => None,
        }
    }

    /// Indica se este perfil possui ao menos o privilégio exigido.
    pub const fn satisfies(self, required: Self) -> bool {
        match (self, required) {
            (Self::Admin, _) => true,
            (Self::Manager, Self::Manager | Self::Operator) => true,
            (Self::Operator, Self::Operator) => true,
            _ => false,
        }
    }
}

/// Corpo padrão de erro retornado pela API HTTP.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiErrorBody {
    pub code: String,
    pub message: String,
}

/// Evento publicado via SSE (`GET /api/v1/events`) após commits de escrita no servidor.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    CatalogChanged,
    StockChanged { product_ids: Vec<Uuid> },
    CustomerChanged { customer_id: Uuid },
    OrderChanged { order_id: Uuid },
    SaleChanged { sale_id: Uuid },
    RentalChanged { rental_id: Uuid },
    DeliveryChanged { delivery_id: Uuid },
    CashFlowChanged,
    UserChanged { user_id: Uuid },
}

// ---------- Autenticação e Usuários ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub client_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserDto {
    pub id: Uuid,
    pub username: String,
    pub full_name: String,
    pub role: Role,
    pub active: bool,
    pub version: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginResponse {
    pub token: String,
    pub user: UserDto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub full_name: String,
    pub password: String,
    pub role: Role,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateUserRequest {
    pub full_name: String,
    pub role: Role,
    pub new_password: Option<String>,
    pub expected_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetActiveRequest {
    pub active: bool,
    pub expected_version: Option<i64>,
}

// ---------- Produtos e Estoque ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductDto {
    pub id: Uuid,
    pub sku: String,
    pub name: String,
    pub description: String,
    pub category_id: Option<Uuid>,
    pub purchase_price_cents: i64,
    pub sale_price_cents: i64,
    pub stock_quantity: i64,
    pub min_stock: i64,
    pub unit: String,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertProductRequest {
    pub sku: String,
    pub name: String,
    pub description: String,
    pub category_id: Option<Uuid>,
    pub purchase_price_cents: i64,
    pub sale_price_cents: i64,
    pub min_stock: i64,
    pub unit: String,
    pub expected_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockMovementRequest {
    pub product_id: Uuid,
    /// `"entry"`, `"exit"` ou `"adjust"`
    pub kind: String,
    pub quantity: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockMovementDto {
    pub id: Uuid,
    pub product_id: Uuid,
    pub kind: String,
    pub delta: i64,
    pub balance_after: i64,
    pub reason: String,
    pub occurred_at: NaiveDateTime,
}

// ---------- Clientes, Pedidos, Vendas e Pagamentos ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateOrderRequest {
    pub customer_id: Uuid,
    pub origin: String,
    pub receive_mode: String,
    pub delivery_street: Option<String>,
    pub delivery_neighborhood: Option<String>,
    pub delivery_city: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderItemRequest {
    pub product_id: Uuid,
    pub quantity: i64,
    pub unit_price_cents: i64,
    pub discount_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetOrderItemsRequest {
    pub items: Vec<OrderItemRequest>,
    pub expected_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaleDto {
    pub id: Uuid,
    pub number: String,
    pub order_id: Uuid,
    pub customer_id: Uuid,
    pub status: String,
    pub total_cents: i64,
    pub received_cents: i64,
    pub balance_cents: i64,
    pub version: i64,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelReasonRequest {
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterPaymentRequest {
    pub method: String,
    pub amount_cents: i64,
    #[serde(default)]
    pub notes: String,
    pub account_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentDto {
    pub id: Uuid,
    pub method: String,
    pub amount_cents: i64,
    pub paid_at: NaiveDateTime,
    pub notes: String,
}

// ---------- Locações ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRentalLineRequest {
    pub rental_item_id: Uuid,
    pub quantity: i64,
    pub unit_price_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRentalRequest {
    pub customer_id: Uuid,
    pub pickup_at: NaiveDateTime,
    pub expected_return_at: NaiveDateTime,
    #[serde(default)]
    pub discount_cents: i64,
    pub lines: Vec<CreateRentalLineRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RentalDto {
    pub id: Uuid,
    pub number: String,
    pub customer_id: Uuid,
    pub status: String,
    pub pickup_at: NaiveDateTime,
    pub expected_return_at: NaiveDateTime,
    pub total_cents: i64,
    pub version: i64,
}

// ---------- Saúde e Backups ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
    pub schema_version: i64,
    pub server_time: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupInfoDto {
    pub file_name: String,
}

// ---------- Categorias e Clientes ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryDto {
    pub id: Uuid,
    pub name: String,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertCategoryRequest {
    pub name: String,
    pub expected_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomerDto {
    pub id: Uuid,
    pub person_type: String,
    pub name: String,
    pub document: Option<String>,
    pub phone: Option<String>,
    pub whatsapp: Option<String>,
    pub street: Option<String>,
    pub neighborhood: Option<String>,
    pub city: Option<String>,
    pub notes: String,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertCustomerRequest {
    pub person_type: String,
    pub name: String,
    pub document: Option<String>,
    pub phone: Option<String>,
    pub whatsapp: Option<String>,
    pub street: Option<String>,
    pub neighborhood: Option<String>,
    pub city: Option<String>,
    #[serde(default)]
    pub notes: String,
    pub expected_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderItemDto {
    pub id: Uuid,
    pub product_id: Uuid,
    pub quantity: i64,
    pub unit_price_cents: i64,
    pub discount_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderDto {
    pub id: Uuid,
    pub customer_id: Uuid,
    pub status: String,
    pub origin: String,
    pub receive_mode: String,
    pub order_discount_cents: i64,
    pub notes: String,
    pub items: Vec<OrderItemDto>,
    pub version: i64,
    pub created_at: NaiveDateTime,
}

// ---------- Entregadores e Entregas ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelivererDto {
    pub id: Uuid,
    pub name: String,
    pub phone: String,
    pub document: Option<String>,
    pub notes: String,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateDelivererRequest {
    pub name: String,
    pub phone: String,
    pub document: Option<String>,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateDeliveryRequest {
    pub order_id: Uuid,
    pub contact_phone: String,
    #[serde(default)]
    pub fee_cents: i64,
    #[serde(default)]
    pub notes: String,
    pub scheduled_for: Option<NaiveDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignDeliveryRequest {
    pub deliverer_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompleteDeliveryRequest {
    pub received_by: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryDto {
    pub id: Uuid,
    pub order_id: Uuid,
    pub customer_id: Uuid,
    pub status: String,
    pub contact_phone: String,
    pub fee_cents: i64,
    pub scheduled_for: Option<NaiveDateTime>,
    pub completed_at: Option<NaiveDateTime>,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliveryPanelDto {
    pub today: usize,
    pub upcoming: usize,
    pub overdue: usize,
    pub awaiting_deliverer: usize,
    pub assigned: usize,
    pub in_progress: usize,
    pub completed: usize,
    pub not_delivered: usize,
    pub cancelled: usize,
}

// ---------- Fluxo de Caixa ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashAccountDto {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    pub initial_balance_cents: i64,
    pub active: bool,
    pub notes: String,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountBalanceDto {
    pub account: CashAccountDto,
    pub total_in_cents: i64,
    pub total_out_cents: i64,
    pub current_balance_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateCashAccountRequest {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub initial_balance_cents: i64,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashCategoryDto {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateCashCategoryRequest {
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordCashMovementRequest {
    pub account_id: Uuid,
    pub category_id: Uuid,
    pub amount_cents: i64,
    pub occurred_at: Option<NaiveDateTime>,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordTransferRequest {
    pub from_account_id: Uuid,
    pub to_account_id: Uuid,
    pub amount_cents: i64,
    pub occurred_at: Option<NaiveDateTime>,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashMovementDto {
    pub id: Uuid,
    pub account_id: Uuid,
    pub category_id: Option<Uuid>,
    pub kind: String,
    pub direction: String,
    pub amount_cents: i64,
    pub occurred_at: NaiveDateTime,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeriodBucketDto {
    pub label: String,
    pub income_cents: i64,
    pub expense_cents: i64,
    pub net_cents: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashFlowSummaryDto {
    pub income_cents: i64,
    pub expense_cents: i64,
    pub net_cents: i64,
    pub consolidated_balance_cents: i64,
    pub pending_receivables_cents: i64,
    pub projected_balance_cents: i64,
    pub buckets: Vec<PeriodBucketDto>,
}

// ---------- Relatórios ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportTableDto {
    pub title: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub summary: String,
}

// ---------- Emitente ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssuerDto {
    pub id: Uuid,
    pub person_type: String,
    pub legal_name: String,
    pub trade_name: String,
    pub document: String,
    pub state_registration: String,
    pub municipal_registration: String,
    pub street: String,
    pub complement: String,
    pub neighborhood: String,
    pub city: String,
    pub state: String,
    pub postal_code: String,
    pub phone: Option<String>,
    pub whatsapp: Option<String>,
    pub email: String,
    pub website: String,
    pub logo_path: Option<String>,
    pub contact_person: String,
    pub notes: String,
    pub tax_regime: String,
    pub main_cnae: String,
    pub certificate_path: Option<String>,
    pub nfce_csc_id: String,
    pub nfce_csc: String,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertIssuerRequest {
    pub person_type: String,
    pub legal_name: String,
    #[serde(default)]
    pub trade_name: String,
    pub document: String,
    #[serde(default)]
    pub state_registration: String,
    #[serde(default)]
    pub municipal_registration: String,
    #[serde(default)]
    pub street: String,
    #[serde(default)]
    pub complement: String,
    #[serde(default)]
    pub neighborhood: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub postal_code: String,
    pub phone: Option<String>,
    pub whatsapp: Option<String>,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub website: String,
    pub logo_path: Option<String>,
    #[serde(default)]
    pub contact_person: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tax_regime: String,
    #[serde(default)]
    pub main_cnae: String,
    pub certificate_path: Option<String>,
    #[serde(default)]
    pub nfce_csc_id: String,
    #[serde(default)]
    pub nfce_csc: String,
}
