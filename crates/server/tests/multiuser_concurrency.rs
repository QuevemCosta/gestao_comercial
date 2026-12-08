//! Testes de estresse, concorrência real, idempotência, optimistic locking, RBAC e SSE
//! contra o servidor `gestao_servidor` rodando em porta efêmera com SQLite WAL real.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use chrono::{Local, NaiveDate};
use gestao_comercial_core::application::clock::SystemClock;
use gestao_comercial_core::application::customers::Customers;
use gestao_comercial_core::application::rentals::Rentals;
use gestao_comercial_core::domain::customer::{CustomerData, PersonType};
use gestao_comercial_core::domain::rental_item::RentalItemData;
use gestao_comercial_core::domain::value_objects::Money;
use gestao_comercial_core::infrastructure::auth_store;
use gestao_comercial_core::infrastructure::database::SqlitePool;
use gestao_comercial_protocol::{
    CancelReasonRequest, CashAccountDto, CashCategoryDto, CashMovementDto, CategoryDto,
    CreateOrderRequest, CreateRentalLineRequest, CreateRentalRequest, CreateUserRequest,
    CustomerDto, LoginRequest, LoginResponse, OrderItemRequest, PaymentDto, ProductDto,
    RecordCashMovementRequest, RegisterPaymentRequest, ReportTableDto, Role, SaleDto, ServerEvent,
    SetActiveRequest, SetOrderItemsRequest, StockMovementRequest, UpsertCategoryRequest,
    UpsertCustomerRequest, UpsertProductRequest, UserDto,
};
use gestao_comercial_server::{build_router, AppState};
use reqwest::{Client, StatusCode};
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use uuid::Uuid;

struct TestServer {
    base_url: String,
    pool: SqlitePool,
    admin_token: String,
    manager_token: String,
    operator_token: String,
    _temp_dir: PathBuf,
}

impl TestServer {
    async fn start() -> Self {
        let dir = std::env::temp_dir().join(format!("gestao_multiuser_test_{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).expect("cria diretório temporário");
        let db_path = dir.join("loja.db");
        let backup_dir = dir.join("backups");

        let pool = SqlitePool::open(&db_path).expect("abre pool SQLite WAL");
        let now = Local::now().naive_local();
        pool.write(|db| {
            auth_store::create_user(db.connection_mut(), "admin", "Admin", "admin123", Role::Admin, now)?;
            auth_store::create_user(db.connection_mut(), "gerente", "Gerente", "gerente123", Role::Manager, now)?;
            auth_store::create_user(db.connection_mut(), "operador", "Operador", "operador123", Role::Operator, now)?;
            Ok(())
        })
        .expect("cria usuários de teste");

        let state = AppState::new(pool.clone(), backup_dir);
        let app = build_router(state);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind porta efêmera");
        let addr: SocketAddr = listener.local_addr().expect("local_addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base_url = format!("http://{addr}");
        let http = Client::new();

        let admin_token = login(&http, &base_url, "admin", "admin123").await.token;
        let manager_token = login(&http, &base_url, "gerente", "gerente123").await.token;
        let operator_token = login(&http, &base_url, "operador", "operador123").await.token;

        Self {
            base_url,
            pool,
            admin_token,
            manager_token,
            operator_token,
            _temp_dir: dir,
        }
    }

    fn seed_customer(&self) -> Uuid {
        self.pool
            .write(|db| {
                let clock = SystemClock;
                let data = CustomerData {
                    person_type: PersonType::Individual,
                    name: "Cliente Teste".to_owned(),
                    document: None,
                    phone: Some("11999998888".to_owned()),
                    whatsapp: None,
                    address: None,
                    notes: String::new(),
                };
                let customer = Customers::new(db, &clock).register(data)?;
                Ok(customer.id())
            })
            .expect("cadastra cliente")
    }

    fn seed_rental_item(&self, total_quantity: i64) -> Uuid {
        self.pool
            .write(|db| {
                let clock = SystemClock;
                let data = RentalItemData {
                    name: "Gerador 5kVA".to_owned(),
                    description: String::new(),
                    category: "Equipamentos".to_owned(),
                    rental_price: Money::from_cents(25_000),
                    notes: String::new(),
                };
                let item = Rentals::new(db, &clock).register_item(data, total_quantity)?;
                Ok(item.id())
            })
            .expect("cadastra item de locação")
    }
}

async fn login(http: &Client, base_url: &str, username: &str, password: &str) -> LoginResponse {
    let resp = http
        .post(format!("{base_url}/api/v1/auth/login"))
        .json(&LoginRequest {
            username: username.to_owned(),
            password: password.to_owned(),
            client_name: "teste".to_owned(),
        })
        .send()
        .await
        .expect("login request");
    assert_eq!(resp.status(), StatusCode::OK);
    resp.json::<LoginResponse>().await.expect("login json")
}

async fn create_product_with_stock(
    http: &Client,
    server: &TestServer,
    sku: &str,
    stock: i64,
) -> ProductDto {
    let prod_resp = http
        .post(format!("{}/api/v1/products", server.base_url))
        .bearer_auth(&server.manager_token)
        .json(&UpsertProductRequest {
            sku: sku.to_owned(),
            name: format!("Produto {sku}"),
            description: String::new(),
            category_id: None,
            purchase_price_cents: 5_000,
            sale_price_cents: 10_000,
            min_stock: 1,
            unit: "un".to_owned(),
            expected_version: None,
        })
        .send()
        .await
        .expect("cria produto");
    assert_eq!(prod_resp.status(), StatusCode::CREATED);
    let product: ProductDto = prod_resp.json().await.expect("product json");

    if stock > 0 {
        let mov_resp = http
            .post(format!("{}/api/v1/stock/movements", server.base_url))
            .bearer_auth(&server.manager_token)
            .json(&StockMovementRequest {
                product_id: product.id,
                kind: "entry".to_owned(),
                quantity: stock,
                reason: "Estoque inicial".to_owned(),
            })
            .send()
            .await
            .expect("entrada estoque");
        assert_eq!(mov_resp.status(), StatusCode::CREATED);
    }

    product
}

async fn create_order_with_item(
    http: &Client,
    server: &TestServer,
    customer_id: Uuid,
    product_id: Uuid,
    qty: i64,
    unit_price_cents: i64,
) -> Uuid {
    let resp = http
        .post(format!("{}/api/v1/orders", server.base_url))
        .bearer_auth(&server.operator_token)
        .json(&CreateOrderRequest {
            customer_id,
            origin: "in_person".to_owned(),
            receive_mode: "pickup".to_owned(),
            delivery_street: None,
            delivery_neighborhood: None,
            delivery_city: None,
        })
        .send()
        .await
        .expect("cria pedido");
    assert_eq!(resp.status(), StatusCode::CREATED);
    let val: serde_json::Value = resp.json().await.expect("order json");
    let order_id: Uuid = serde_json::from_value(val["id"].clone()).expect("order uuid");

    let items_resp = http
        .put(format!("{}/api/v1/orders/{order_id}/items", server.base_url))
        .bearer_auth(&server.operator_token)
        .json(&SetOrderItemsRequest {
            items: vec![OrderItemRequest {
                product_id,
                quantity: qty,
                unit_price_cents,
                discount_cents: 0,
            }],
            expected_version: Some(1),
        })
        .send()
        .await
        .expect("define itens");
    assert_eq!(items_resp.status(), StatusCode::OK);
    order_id
}

/// Cenário crítico principal: 1 produto físico no estoque e 10 vendas disparadas simultaneamente.
/// Exatamente 1 venda pode ser confirmada; as outras 9 devem falhar com 422 e saldo final == 0.
#[tokio::test]
async fn one_product_in_stock_ten_concurrent_sales_only_one_succeeds() {
    let server = TestServer::start().await;
    let http = Client::new();
    let customer_id = server.seed_customer();
    let product = create_product_with_stock(&http, &server, "UNICO-01", 1).await;

    let mut order_ids = Vec::new();
    for _ in 0..10 {
        let oid = create_order_with_item(&http, &server, customer_id, product.id, 1, 10_000).await;
        order_ids.push(oid);
    }

    let mut set = JoinSet::new();
    for oid in order_ids {
        let client = http.clone();
        let url = format!("{}/api/v1/orders/{oid}/confirm", server.base_url);
        let token = server.operator_token.clone();
        set.spawn(async move {
            client
                .post(url)
                .bearer_auth(token)
                .header("idempotency-key", Uuid::now_v7().to_string())
                .send()
                .await
                .expect("confirm request")
                .status()
        });
    }

    let mut created = 0usize;
    let mut rejected = 0usize;
    while let Some(res) = set.join_next().await {
        match res.expect("task ok") {
            StatusCode::CREATED => created += 1,
            StatusCode::UNPROCESSABLE_ENTITY => rejected += 1,
            other => panic!("status inesperado na confirmação concorrente: {other}"),
        }
    }

    assert_eq!(created, 1, "exatamente 1 venda deve ser confirmada");
    assert_eq!(rejected, 9, "as outras 9 vendas devem ser rejeitadas por falta de estoque");

    // Confirma que o saldo final no banco é exatamente 0 e apenas 1 venda existe.
    let products: Vec<ProductDto> = http
        .get(format!("{}/api/v1/products", server.base_url))
        .bearer_auth(&server.operator_token)
        .send()
        .await
        .expect("list products")
        .json()
        .await
        .expect("products json");
    let updated = products.iter().find(|p| p.id == product.id).expect("produto encontrado");
    assert_eq!(updated.stock_quantity, 0);

    let sales: Vec<SaleDto> = http
        .get(format!("{}/api/v1/sales", server.base_url))
        .bearer_auth(&server.operator_token)
        .send()
        .await
        .expect("list sales")
        .json()
        .await
        .expect("sales json");
    assert_eq!(sales.len(), 1);
}

/// 1 unidade de item de locação e 10 reservas simultâneas para o mesmo período: zero overbooking.
#[tokio::test]
async fn one_rental_unit_ten_concurrent_bookings_no_overbooking() {
    let server = TestServer::start().await;
    let http = Client::new();
    let customer_id = server.seed_customer();
    let item_id = server.seed_rental_item(1);

    let pickup = NaiveDate::from_ymd_opt(2027, 5, 10)
        .unwrap()
        .and_hms_opt(9, 0, 0)
        .unwrap();
    let ret = NaiveDate::from_ymd_opt(2027, 5, 12)
        .unwrap()
        .and_hms_opt(18, 0, 0)
        .unwrap();

    let mut set = JoinSet::new();
    for _ in 0..10 {
        let client = http.clone();
        let url = format!("{}/api/v1/rentals", server.base_url);
        let token = server.operator_token.clone();
        set.spawn(async move {
            client
                .post(url)
                .bearer_auth(token)
                .header("idempotency-key", Uuid::now_v7().to_string())
                .json(&CreateRentalRequest {
                    customer_id,
                    pickup_at: pickup,
                    expected_return_at: ret,
                    discount_cents: 0,
                    lines: vec![CreateRentalLineRequest {
                        rental_item_id: item_id,
                        quantity: 1,
                        unit_price_cents: 25_000,
                    }],
                })
                .send()
                .await
                .expect("rental request")
                .status()
        });
    }

    let mut created = 0usize;
    let mut rejected = 0usize;
    while let Some(res) = set.join_next().await {
        match res.expect("task ok") {
            StatusCode::CREATED => created += 1,
            StatusCode::UNPROCESSABLE_ENTITY => rejected += 1,
            other => panic!("status inesperado em locação concorrente: {other}"),
        }
    }

    assert_eq!(created, 1);
    assert_eq!(rejected, 9);
}

/// Pagamentos concorrentes não ultrapassam o saldo e Idempotency-Key impede duplicação em replay.
#[tokio::test]
async fn concurrent_payments_and_idempotency_key_replay() {
    let server = TestServer::start().await;
    let http = Client::new();
    let customer_id = server.seed_customer();
    let product = create_product_with_stock(&http, &server, "PAG-01", 5).await;
    let order_id = create_order_with_item(&http, &server, customer_id, product.id, 1, 10_000).await;

    let sale: SaleDto = http
        .post(format!("{}/api/v1/orders/{order_id}/confirm", server.base_url))
        .bearer_auth(&server.operator_token)
        .send()
        .await
        .expect("confirm")
        .json()
        .await
        .expect("sale json");

    // 1) Replay idempotente de pagamento parcial (R$ 40,00) com a MESMA Idempotency-Key.
    let same_key = Uuid::now_v7().to_string();
    let req_partial = RegisterPaymentRequest {
        method: "pix".to_owned(),
        amount_cents: 4_000,
        notes: "Sinal".to_owned(),
        account_id: None,
    };
    let p1: PaymentDto = http
        .post(format!("{}/api/v1/sales/{}/payments", server.base_url, sale.id))
        .bearer_auth(&server.operator_token)
        .header("idempotency-key", &same_key)
        .json(&req_partial)
        .send()
        .await
        .expect("p1")
        .json()
        .await
        .expect("p1 json");
    let p2: PaymentDto = http
        .post(format!("{}/api/v1/sales/{}/payments", server.base_url, sale.id))
        .bearer_auth(&server.operator_token)
        .header("idempotency-key", &same_key)
        .json(&req_partial)
        .send()
        .await
        .expect("p2")
        .json()
        .await
        .expect("p2 json");
    assert_eq!(p1.id, p2.id, "replay com mesma Idempotency-Key deve devolver o mesmo pagamento");

    // 2) 5 pagamentos concorrentes do saldo restante (R$ 60,00) com chaves distintas: só 1 pode passar.
    let mut set = JoinSet::new();
    for _ in 0..5 {
        let client = http.clone();
        let url = format!("{}/api/v1/sales/{}/payments", server.base_url, sale.id);
        let token = server.operator_token.clone();
        set.spawn(async move {
            client
                .post(url)
                .bearer_auth(token)
                .header("idempotency-key", Uuid::now_v7().to_string())
                .json(&RegisterPaymentRequest {
                    method: "cash".to_owned(),
                    amount_cents: 6_000,
                    notes: "Quitação".to_owned(),
                    account_id: None,
                })
                .send()
                .await
                .expect("pay request")
                .status()
        });
    }

    let mut ok_count = 0usize;
    let mut rejected = 0usize;
    while let Some(res) = set.join_next().await {
        match res.expect("task ok") {
            StatusCode::CREATED => ok_count += 1,
            StatusCode::UNPROCESSABLE_ENTITY => rejected += 1,
            other => panic!("status inesperado em pagamento concorrente: {other}"),
        }
    }
    assert_eq!(ok_count, 1);
    assert_eq!(rejected, 4);
}

/// Optimistic Locking: impede Lost Update quando dois usuários editam o mesmo produto.
#[tokio::test]
async fn optimistic_locking_rejects_stale_version_update() {
    let server = TestServer::start().await;
    let http = Client::new();
    let product = create_product_with_stock(&http, &server, "OPT-01", 0).await;
    assert_eq!(product.version, 1);

    // Usuário A salva usando version = 1 -> sucesso, version vai para 2.
    let resp_a = http
        .put(format!("{}/api/v1/products/{}", server.base_url, product.id))
        .bearer_auth(&server.manager_token)
        .json(&UpsertProductRequest {
            sku: "OPT-01".to_owned(),
            name: "Nome atualizado por A".to_owned(),
            description: String::new(),
            category_id: None,
            purchase_price_cents: 5_000,
            sale_price_cents: 12_000,
            min_stock: 1,
            unit: "un".to_owned(),
            expected_version: Some(1),
        })
        .send()
        .await
        .expect("update A");
    assert_eq!(resp_a.status(), StatusCode::OK);
    let updated_a: ProductDto = resp_a.json().await.expect("updated A");
    assert_eq!(updated_a.version, 2);

    // Usuário B tenta salvar ainda com version = 1 -> 409 Conflict!
    let resp_b = http
        .put(format!("{}/api/v1/products/{}", server.base_url, product.id))
        .bearer_auth(&server.manager_token)
        .json(&UpsertProductRequest {
            sku: "OPT-01".to_owned(),
            name: "Sobrescrita acidental de B".to_owned(),
            description: String::new(),
            category_id: None,
            purchase_price_cents: 5_000,
            sale_price_cents: 9_000,
            min_stock: 1,
            unit: "un".to_owned(),
            expected_version: Some(1),
        })
        .send()
        .await
        .expect("update B");
    assert_eq!(resp_b.status(), StatusCode::CONFLICT);
}

/// RBAC: Operador não pode cancelar vendas nem fazer backup; Gerente cancela mas não administra usuários/backup; Admin faz tudo.
#[tokio::test]
async fn rbac_enforces_admin_manager_operator_boundaries() {
    let server = TestServer::start().await;
    let http = Client::new();
    let customer_id = server.seed_customer();
    let product = create_product_with_stock(&http, &server, "RBAC-01", 2).await;
    let order_id = create_order_with_item(&http, &server, customer_id, product.id, 1, 10_000).await;

    let sale: SaleDto = http
        .post(format!("{}/api/v1/orders/{order_id}/confirm", server.base_url))
        .bearer_auth(&server.operator_token)
        .send()
        .await
        .expect("confirm")
        .json()
        .await
        .expect("sale");

    // Operador tentando cancelar venda -> 403 Forbidden.
    let op_cancel = http
        .post(format!("{}/api/v1/sales/{}/cancel", server.base_url, sale.id))
        .bearer_auth(&server.operator_token)
        .json(&CancelReasonRequest {
            reason: "tentativa operador".to_owned(),
        })
        .send()
        .await
        .expect("op cancel");
    assert_eq!(op_cancel.status(), StatusCode::FORBIDDEN);

    // Gerente tentando criar backup (exclusivo Admin) -> 403 Forbidden.
    let mgr_backup = http
        .post(format!("{}/api/v1/admin/backups", server.base_url))
        .bearer_auth(&server.manager_token)
        .send()
        .await
        .expect("mgr backup");
    assert_eq!(mgr_backup.status(), StatusCode::FORBIDDEN);

    // Gerente cancela venda -> 200 OK.
    let mgr_cancel = http
        .post(format!("{}/api/v1/sales/{}/cancel", server.base_url, sale.id))
        .bearer_auth(&server.manager_token)
        .json(&CancelReasonRequest {
            reason: "cancelamento autorizado".to_owned(),
        })
        .send()
        .await
        .expect("mgr cancel");
    assert_eq!(mgr_cancel.status(), StatusCode::OK);

    // Admin cria backup -> 201 Created.
    let adm_backup = http
        .post(format!("{}/api/v1/admin/backups", server.base_url))
        .bearer_auth(&server.admin_token)
        .send()
        .await
        .expect("adm backup");
    assert_eq!(adm_backup.status(), StatusCode::CREATED);

    // Admin cria novo operador e depois o desativa -> sessão do operador é revogada imediatamente.
    let new_user: UserDto = http
        .post(format!("{}/api/v1/users", server.base_url))
        .bearer_auth(&server.admin_token)
        .json(&CreateUserRequest {
            username: "caixa2".to_owned(),
            full_name: "Caixa Dois".to_owned(),
            password: "senha123".to_owned(),
            role: Role::Operator,
        })
        .send()
        .await
        .expect("create user")
        .json()
        .await
        .expect("user json");

    let caixa2_token = login(&http, &server.base_url, "caixa2", "senha123").await.token;
    let deact = http
        .patch(format!("{}/api/v1/users/{}/active", server.base_url, new_user.id))
        .bearer_auth(&server.admin_token)
        .json(&SetActiveRequest {
            active: false,
            expected_version: Some(1),
        })
        .send()
        .await
        .expect("deactivate");
    assert_eq!(deact.status(), StatusCode::OK);

    let after_revoke = http
        .get(format!("{}/api/v1/products", server.base_url))
        .bearer_auth(&caixa2_token)
        .send()
        .await
        .expect("after revoke");
    assert_eq!(after_revoke.status(), StatusCode::UNAUTHORIZED);
}

/// SSE: outro terminal conectado recebe `StockChanged` em tempo real quando uma venda é confirmada.
#[tokio::test]
async fn sse_broadcasts_stock_change_to_other_terminal() {
    let server = TestServer::start().await;
    let http = Client::new();
    let customer_id = server.seed_customer();
    let product = create_product_with_stock(&http, &server, "SSE-01", 3).await;
    let order_id = create_order_with_item(&http, &server, customer_id, product.id, 1, 10_000).await;

    let mut sse_resp = http
        .get(format!("{}/api/v1/events", server.base_url))
        .bearer_auth(&server.operator_token)
        .send()
        .await
        .expect("connect sse");
    assert_eq!(sse_resp.status(), StatusCode::OK);

    // Dispara confirmação de venda em outro terminal.
    let confirm_resp = http
        .post(format!("{}/api/v1/orders/{order_id}/confirm", server.base_url))
        .bearer_auth(&server.operator_token)
        .send()
        .await
        .expect("confirm");
    assert_eq!(confirm_resp.status(), StatusCode::CREATED);

    // Lê do stream SSE com timeout curto e verifica recebimento de StockChanged com o product.id.
    let received = tokio::time::timeout(Duration::from_secs(5), async {
        let mut buf = String::new();
        while let Ok(Some(chunk)) = sse_resp.chunk().await {
            buf.push_str(&String::from_utf8_lossy(&chunk));
            for line in buf.lines() {
                if let Some(data) = line.strip_prefix("data:") {
                    if let Ok(ServerEvent::StockChanged { product_ids }) =
                        serde_json::from_str::<ServerEvent>(data.trim())
                    {
                        if product_ids.contains(&product.id) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    })
    .await
    .expect("timeout aguardando evento SSE");

    assert!(received, "terminal conectado deveria receber StockChanged via SSE");
}

/// Rotas estendidas: categorias, clientes, fluxo de caixa (com idempotência) e relatórios com RBAC.
#[tokio::test]
async fn extended_routes_respect_rbac_and_idempotency() {
    let server = TestServer::start().await;
    let http = Client::new();

    // Operador pode cadastrar cliente.
    let cust_resp = http
        .post(format!("{}/api/v1/customers", server.base_url))
        .bearer_auth(&server.operator_token)
        .json(&UpsertCustomerRequest {
            person_type: "individual".to_owned(),
            name: "Maria da Silva".to_owned(),
            document: None,
            phone: Some("11988887777".to_owned()),
            whatsapp: None,
            street: None,
            neighborhood: None,
            city: None,
            notes: String::new(),
            expected_version: None,
        })
        .send()
        .await
        .expect("create customer");
    assert_eq!(cust_resp.status(), StatusCode::CREATED);
    let customer: CustomerDto = cust_resp.json().await.expect("customer json");
    assert_eq!(customer.version, 1);

    // Operador NÃO pode consultar saldos de caixa nem gerar relatórios financeiros (403).
    let op_bal = http
        .get(format!("{}/api/v1/cash/balances", server.base_url))
        .bearer_auth(&server.operator_token)
        .send()
        .await
        .expect("op balances");
    assert_eq!(op_bal.status(), StatusCode::FORBIDDEN);

    let op_rep = http
        .get(format!("{}/api/v1/reports/faturamento?from=2026-01-01&to=2026-12-31", server.base_url))
        .bearer_auth(&server.operator_token)
        .send()
        .await
        .expect("op report");
    assert_eq!(op_rep.status(), StatusCode::FORBIDDEN);

    // Gerente cria categoria de produto.
    let cat_resp = http
        .post(format!("{}/api/v1/categories", server.base_url))
        .bearer_auth(&server.manager_token)
        .json(&UpsertCategoryRequest {
            name: "Ferramentas".to_owned(),
            expected_version: None,
        })
        .send()
        .await
        .expect("create category");
    assert_eq!(cat_resp.status(), StatusCode::CREATED);
    let _cat: CategoryDto = cat_resp.json().await.expect("category json");

    // Gerente registra receita no fluxo de caixa com Idempotency-Key e repete a requisição -> mesmo ID.
    let accounts: Vec<CashAccountDto> = http
        .get(format!("{}/api/v1/cash/accounts", server.base_url))
        .bearer_auth(&server.manager_token)
        .send()
        .await
        .expect("accounts")
        .json()
        .await
        .expect("accounts json");
    let cash_cats: Vec<CashCategoryDto> = http
        .get(format!("{}/api/v1/cash/categories", server.base_url))
        .bearer_auth(&server.manager_token)
        .send()
        .await
        .expect("cash cats")
        .json()
        .await
        .expect("cash cats json");
    let income_cat = cash_cats.iter().find(|c| c.kind == "income").expect("income cat");

    let key = Uuid::now_v7().to_string();
    let req = RecordCashMovementRequest {
        account_id: accounts[0].id,
        category_id: income_cat.id,
        amount_cents: 15_000,
        occurred_at: None,
        description: "Receita avulsa".to_owned(),
    };
    let m1: CashMovementDto = http
        .post(format!("{}/api/v1/cash/income", server.base_url))
        .bearer_auth(&server.manager_token)
        .header("idempotency-key", &key)
        .json(&req)
        .send()
        .await
        .expect("m1")
        .json()
        .await
        .expect("m1 json");
    let m2: CashMovementDto = http
        .post(format!("{}/api/v1/cash/income", server.base_url))
        .bearer_auth(&server.manager_token)
        .header("idempotency-key", &key)
        .json(&req)
        .send()
        .await
        .expect("m2")
        .json()
        .await
        .expect("m2 json");
    assert_eq!(m1.id, m2.id, "replay idempotente no fluxo de caixa não deve duplicar lançamento");

    // Gerente gera relatório de faturamento.
    let rep: ReportTableDto = http
        .get(format!("{}/api/v1/reports/faturamento?from=2026-01-01&to=2026-12-31", server.base_url))
        .bearer_auth(&server.manager_token)
        .send()
        .await
        .expect("mgr report")
        .json()
        .await
        .expect("report json");
    assert_eq!(rep.title, "Faturamento e recebimentos");
}
