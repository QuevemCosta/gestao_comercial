# Documentação Técnica e Arquitetura — Gestão Comercial

Este documento descreve a arquitetura, o workspace multi-crate, o modelo de domínio, as regras de negócio, a modelagem de banco de dados, o servidor HTTP/SSE com bandeja do sistema, o cliente desktop Slint e a estratégia de testes do **Gestão Comercial** (`v1.0.0`).

---

## 1. Visão Geral da Arquitetura

O projeto é organizado como um **Cargo Workspace com 4 crates**, seguindo uma **arquitetura em camadas inspirada em Clean/Hexagonal Architecture**. O núcleo de negócio (`gestao-comercial-core`) permanece completamente desacoplado de HTTP/Axum e da interface Slint, sendo reutilizado tanto pelo servidor multi-usuário quanto pelo cliente em modo local autônomo.

Os crates `crates/core` e `crates/server` aplicam `#![deny(unsafe_code)]`, garantindo segurança de memória estrita em toda a camada de domínio, persistência, API e bandeja do sistema.

```mermaid
flowchart TD
    Client["crates/client (gestao_comercial.exe)\nSlint UI, Login, ApiClient/SSE, Controller"]
    Server["crates/server (gestao_servidor.exe)\nAxum API v1, Auth/RBAC, SSE, Tray Icon"]
    Protocol["crates/protocol\nDTOs, Role, ServerEvent, ApiErrorBody"]
    Core["crates/core\ndomain + application + infrastructure (SQLite WAL)"]

    Client --> Protocol
    Client --> Core
    Client -. "HTTP/JSON + SSE\n(modo multi-usuário)" .-> Server
    Server --> Protocol
    Server --> Core
```

### Responsabilidades por crate e camada

| Crate / Camada | Diretório | Responsabilidade | Restrições |
|---|---|---|---|
| **Protocol** | `crates/protocol/` | Contratos JSON compartilhados entre cliente e servidor (`DTOs`, `Role`, `ServerEvent`, `ApiErrorBody`) | Sem lógica de persistência ou UI |
| **Core — Domain** | `crates/core/src/domain/` | Entidades, objetos de valor, erros de domínio, invariantes, `User`/`Actor` e traits de repositório | Sem SQL, sem `rusqlite`, sem `slint`, sem HTTP |
| **Core — Application** | `crates/core/src/application/` | Casos de uso transacionais, orquestração entre agregados, `Clock` e `Transactor`/`UnitOfWork` | Sem SQL direto e sem detalhes de UI |
| **Core — Infrastructure** | `crates/core/src/infrastructure/` | Implementação SQLite dos repositórios, `Database`, `ReadDatabase`, `SqlitePool`, `auth_store`, migrações (`001`–`008`), backup, config e logs | Implementa os traits definidos em `domain` e `application` |
| **Server** | `crates/server/` | API REST/SSE v1 (`Axum`), autenticação Bearer/Argon2, RBAC, idempotência, ciclo de vida (`RunningServer`) e ícone na bandeja do sistema (`tray.rs`) | `#![deny(unsafe_code)]`; delega regras de negócio ao `core` |
| **Client** | `crates/client/` e `ui/` | Janela Slint (`MainWindow` + login), descoberta de servidor (`terminal_config.rs`), `ApiClient`/SSE com detecção de servidor offline e `Controller` | Sem regras de negócio nem SQL direto |

---

## 2. Stack Tecnológica

Definida no manifesto do workspace (`Cargo.toml`, Edition 2021):

- **Interface gráfica (Cliente)**: `slint = "1.8"` + `slint-build = "1.8"` (compilação estática de `ui/app.slint` em `crates/client/build.rs`).
- **Servidor HTTP/SSE**: `axum = "0.7"`, `tokio = "1"` (`full`), `tokio-stream = "0.1"` (`sync`), `tower-http = "0.6"` (`cors`, `trace`).
- **Cliente HTTP/SSE**: `reqwest = "0.12"` (`json`, `rustls-tls`, `stream`), `serde = "1"`, `serde_json = "1"`.
- **Segurança e autenticação**: `argon2 = "0.5"`, `sha2 = "0.10"`, `rand = "0.8"`.
- **Bandeja do sistema (Servidor)**: `tray-icon = "0.28"`, `winit = "0.30"`, `rfd = "0.15"` (diálogos nativos sem `unsafe`).
- **Persistência**: `rusqlite = "0.32"` com features `bundled` (SQLite embutido) e `functions` (registro da função escalar `search_key`).
- **Datas e identificadores**: `chrono = "0.4"` (`NaiveDate` / `NaiveDateTime` em horário local, `serde`) e `uuid = "1"` (`v7`, `serde`).
- **Normalização textual**: `unicode-normalization = "0.1"` (decomposição NFD para buscas sem acentos).
- **Erros e observabilidade**: `thiserror = "2"`, `anyhow = "1"`, `tracing = "0.1"`, `tracing-subscriber = "0.3"`, `tracing-appender = "0.2"`.
- **Integração Windows**: `directories = "5"` (fallback de pasta de dados) e `winres = "0.1"` (incorporação de `assets/icon.ico` e metadados em `gestao_comercial.exe` e `gestao_servidor.exe`).
- **Perfil release**: `lto = true`, `codegen-units = 1`, `strip = true`.

---

## 3. Camada de Domínio (`crates/core/src/domain/`)

### 3.1. Objetos de Valor e Utilitários

- **`Money`** (`value_objects/money.rs`): encapsula `i64` representando **centavos**. Expõe `checked_add`, `checked_sub` e `checked_mul_qty` retornando `Result<Money, DomainError>` para evitar overflow silencioso. Formatação `Display` no padrão brasileiro (`R$ 1.234,56`).
- **`TaxId`** (`document.rs`): valida CPF (11 dígitos) e CNPJ (14 dígitos) com cálculo de dígitos verificadores e rejeição de sequências repetidas; armazena apenas dígitos.
- **`normalize_phone`** (`contact.rs`): normaliza telefones brasileiros para 10 ou 11 dígitos (remove pontuação e prefixo de país `+55` quando presente).
- **`Address`** (`customer.rs`): exige os três campos preenchidos (`logradouro`, `bairro`, `cidade`) ou nenhum.
- **`Period`** (`rental.rs`): intervalo semiaberto `[start, end)` com invariante `end > start` e detecção de sobreposição `a.start < b.end && b.start < a.end` (períodos adjacentes que apenas se tocam não conflitam).
- **`search_key`** (`text.rs`): converte texto para minúsculas removendo diacríticos via decomposição Unicode NFD (`"Cadeira Giratória"` → `"cadeira giratoria"`).

### 3.2. Entidades e Regras de Negócio Principais

#### Usuários e Perfis (`user.rs`)
- `User` representa operadores do sistema com `username` (único case-insensitive), `full_name`, `role` (`Admin`, `Manager`, `Operator`), `active` e `version` (optimistic locking).
- `Actor` representa a identidade autenticada de uma requisição, com verificação hierárquica `has_role(required)` (`Admin > Manager > Operator`).

#### Catálogo e Estoque (`category.rs`, `product.rs`, `stock.rs`)
- Produtos iniciam sempre com saldo `0` e ativos (`active = true`); SKU é normalizado com `trim()` e `to_uppercase()`.
- O saldo de `Product` **nunca** é atualizado pelo método de edição cadastral (`update_product` omite `stock_quantity`). Toda alteração de saldo exige um `StockMovement` (`Entry`, `Exit`, `Adjustment` ou `Reversal`) com motivo obrigatório.
- Produtos inativos não aceitam movimentações nem inclusão em pedidos.
- Exclusão é lógica (`active = 0`), preservando histórico de movimentações e vendas.
- Saídas acima do saldo disponível são bloqueadas (`DomainError::InsufficientStock`).

#### Clientes e Pedidos (`customer.rs`, `order.rs`)
- Clientes exigem ao menos um contato (`phone` ou `whatsapp`). Se informado, o documento deve corresponder ao `PersonType` (CPF para pessoa física, CNPJ para pessoa jurídica).
- Pedidos nascem em `OrderStatus::Draft` e só podem ser editados, confirmados ou cancelados nesse estado.
- `ReceiveMode::Delivery` exige endereço (se omitido na criação/atualização do pedido, copia o endereço do cadastro do cliente); `ReceiveMode::Pickup` descarta endereço.
- Não são permitidos produtos duplicados no mesmo pedido.
- Descontos (por item e no pedido) não podem exceder o respectivo valor bruto/líquido; reduzir itens revalida o desconto do pedido.
- Pedidos não alteram estoque nem financeiro até a confirmação em venda.

#### Vendas e Pagamentos (`sale.rs`, `payment.rs`)
- **Fluxo atômico de confirmação (`Sales::confirm_order`)**: em uma única `UnitOfWork`, valida o pedido, gera número anual (`V-AAAA-NNNN` via tabela `sequences`), baixa o estoque de cada item (registrando `StockMovement::Exit`), grava `sales`/`sale_items` e marca o pedido como `OrderStatus::Confirmed`.
- **Separação operacional vs. financeiro**: concluir a venda (`SaleStatus::Completed`) não a marca como paga. O `PaymentStatus` (`Pending`, `Partial`, `Paid`) é **derivado** da soma dos pagamentos frente ao total.
- **Cancelamento (`Sales::cancel`)**: só permitido para vendas em `SaleStatus::Confirmed` com motivo obrigatório. Gera movimentos `MovementKind::Reversal` vinculados a cada saída original (`reverses_movement_id`) e integra com entregas (bloqueia cancelamento se a entrega estiver `OutForDelivery` ou `Delivered`; cancela entrega aberta e libera entregador). Se houver valor já recebido, retorna `SaleCancellation.received` para alerta de tratamento manual.
- **Pagamentos**: podem apontar para uma venda **ou** uma locação (`PaymentTarget`), exigem valor `> 0` e não podem exceder o saldo pendente nem ocorrer em operação cancelada.

#### Locações (`rental_item.rs`, `rental.rs`)
- Acervo locável (`RentalItem`) é separado de produtos de venda (`Product`). Entradas (`add_units`) e baixas definitivas (`write_off`) são registradas em `audit_log`.
- Baixas de unidades calculam o `peak_demand` sobre os compromissos abertos e são bloqueadas caso deixem reservas sem capacidade (`WriteOffBlockedByReservations`).
- **Ciclo de vida da locação**:
  - `Reserved` → `Active` (`pick_up`) ou `Cancelled` (`cancel` com motivo).
  - `Active` → `Closed` (automaticamente quando `returned + damaged + lost == quantity` em todas as linhas).
  - **Atraso**: estado derivado (`status == Active && now > expected_return_at && outstanding_units > 0`). Locações ativas vencidas geram compromissos até `NaiveDateTime::MAX`, impedindo novas reservas sobre unidades não devolvidas.
- Devoluções podem ser parciais ou totais e gravam eventos imutáveis em `rental_return_events`.

#### Entregas e Entregadores (`deliverer.rs`, `delivery.rs`)
- Entregadores aceitam apenas CPF como documento opcional e entregadores inativos não podem receber entregas.
- Uma entrega é criada a partir de um pedido confirmado (`ReceiveMode::Delivery`, venda não cancelada, máximo de 1 entrega por pedido).
- **Máquina de estados (`DeliveryStatus`)**:

```mermaid
stateDiagram-v2
    [*] --> AwaitingScheduling
    AwaitingScheduling --> Scheduled: schedule()
    AwaitingScheduling --> Cancelled: cancel()
    Scheduled --> Scheduled: reagendamento
    Scheduled --> OutForDelivery: depart() [exige entregador ativo]
    Scheduled --> Cancelled: cancel()
    OutForDelivery --> Delivered: complete()
    OutForDelivery --> NotDelivered: fail()
    NotDelivered --> Scheduled: reagendamento
    NotDelivered --> Cancelled: cancel()
    Delivered --> [*]
    Cancelled --> [*]
```

- Os conceitos de *"aguardando entregador"* e *"atribuída"* são derivados da existência de atribuição ativa (`unassigned_at IS NULL`) em `delivery_assignments`.
- Reatribuir entregador encerra o registro anterior e abre um novo, preservando o histórico completo (`delivery_status_history`, `delivery_schedules`, `delivery_assignments`).
- Concluir entrega nunca altera o status financeiro da venda.

#### Fluxo de Caixa (`cash_flow.rs`)
- **Contas (`CashAccount`)**: classificadas em `Cash`, `Bank` ou `Pix`. O `initial_balance` é definido na criação (`>= 0`) e preservado após edição; o saldo atual é derivado de `initial_balance + entradas - saídas`.
- **Categorias (`CashCategory`)**: classificadas em `Income` (receita) ou `Expense` (despesa), com unicidade `UNIQUE (kind, name COLLATE NOCASE)` e 10 categorias úteis pré-cadastradas na migração `007`.
- **Movimentações (`CashMovement`)**: imutáveis após gravadas (bloqueio por triggers SQLite), com `amount > 0`, `direction` (`in`/`out`), `kind` (`income`/`expense`/`transfer`) e `origin` (`manual`/`sale_payment`/`rental_payment`).
  - Transferências entre contas distintas geram **dois movimentos vinculados** pelo mesmo `transfer_group_id` (`out` na origem, `in` no destino, sem categoria) e são desconsideradas nos totais de receita/despesa do resumo operacional.
  - **Integração automática**: ao registrar um `Payment` de venda ou locação, a mesma `UnitOfWork` lança automaticamente uma entrada de caixa na conta informada ou na conta ativa padrão correspondente à forma de pagamento (`Cash → Caixa`, `Pix → PIX`, `CreditCard/DebitCard → Banco`), vinculando `origin_id` ao `payment.id`.
  - **Projeção simples**: o resumo lê saldos pendentes de vendas e locações não canceladas para exibir *A receber* e *Projeção simples* (`saldo consolidado + a receber`).

---

## 4. Camada de Aplicação (`crates/core/src/application/`)

Casos de uso organizados por contexto delimitado:

| Módulo | Estrutura | Operações principais |
|---|---|---|
| `catalog.rs` | `Catalog` | CRUD e ativação lógica de categorias e produtos; busca com filtros |
| `stock.rs` | `StockControl` | Entrada, saída, ajuste por contagem física, extrato e alerta de estoque baixo |
| `customers.rs` | `Customers` | Cadastro, edição, ativação lógica e busca de clientes |
| `orders.rs` | `Orders` | Criação de rascunho, substituição de itens, desconto, modalidade, origem, notas e cancelamento |
| `sales.rs` | `Sales` | Confirmação de pedido em venda, conclusão, cancelamento com estorno, pagamentos e resumo |
| `rentals.rs` | `Rentals` | Itens locáveis, entrada/baixa auditada, cálculo de disponibilidade, reserva, retirada, devolução, cancelamento e pagamentos |
| `deliveries.rs` | `Deliveries` | Entregadores, criação por pedido, agendamento, atribuição, transições de status, agendas diária/semanal e painel (janela de 2 h para próximas entregas) |
| `cash_flow.rs` | `CashFlow` | Contas financeiras, categorias de receita/despesa, lançamentos manuais e transferências vinculadas, integração automática com pagamentos e resumos por dia/semana/mês |
| `reports.rs` | `Reports` | Montagem das 12 tabelas gerenciais somente leitura (`ReportTable`) |
| `issuer.rs` | `IssuerService` | Cadastro do emitente (Pessoa Jurídica ou Pessoa Física), validação de CPF/CNPJ, endereço, logo e dados fiscais opcionais |
| `unit_of_work.rs` | `Transactor` / `UnitOfWork` | Abstração transacional agregando os 17 traits de repositório (`begin` para escrita e `begin_read` para leitura) |
| `clock.rs` | `Clock` / `SystemClock` | Abstração de relógio para controle determinístico de tempo nos testes |
| `error.rs` | `AppError` | Erros de caso de uso (`Validation`, `NotFound`, `Conflict`, `Storage`) sem vazamento de erros SQLite |

---

## 5. Camada de Infraestrutura (`crates/core/src/infrastructure/`)

### 5.1. Banco de Dados, Pool Concorrente e Transações (`database.rs`, `migrations.rs`)
- **`Database`**: conexão de leitura/escrita via `Database::open` (arquivo em modo `WAL`) ou `Database::open_in_memory` (testes). Pragmas aplicados: `PRAGMA foreign_keys = ON` (verificado explicitamente), `PRAGMA synchronous = NORMAL`, `busy_timeout = 5s`.
- **`ReadDatabase`**: conexão somente leitura (`SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON`) que aceita apenas `begin_read()` (`TransactionBehavior::Deferred`).
- **`SqlitePool`**: pool usado pelo servidor multi-usuário composto por **1 conexão writer** (`Arc<Mutex<Database>>`) e **6 conexões reader** (`DEFAULT_READER_POOL_SIZE = 6`) distribuídas em round-robin atômico, permitindo múltiplas leituras paralelas simultâneas enquanto escritas são serializadas com segurança em modo WAL.
- Registra a função escalar determinística `search_key(texto)` em todas as conexões.
- `SqliteUnitOfWork` abre transações de escrita com `TransactionBehavior::Immediate` (`BEGIN IMMEDIATE`); ao sofrer drop sem `commit()`, o rollback é automático.
- Atualizações de estoque aplicam proteção otimista adicional (`WHERE id = ?1 AND stock_quantity = ?4`), além do controle otimista por `version` introduzido na migração `008`.

### 5.2. Autenticação e Auditoria (`auth_store.rs`)
- Senhas armazenadas com hash **Argon2id** (sal aleatório por usuário).
- Sessões criadas com token criptograficamente aleatório; apenas o hash **SHA-256** do token é gravado na tabela `sessions` (com `expires_at` e `revoked_at`).
- `ensure_bootstrap_admin`: cria automaticamente o usuário administrador inicial no primeiro boot quando a tabela `users` está vazia.
- Auditoria enriquecida com `user_id` e `entity_uuid` em `audit_log`.

### 5.3. Esquema Relacional (`migrations/001` a `008`)

Todas as tabelas utilizam `STRICT`, chaves estrangeiras ativas e `CHECK` constraints espelhando as invariantes do domínio:

| Migração | Tabelas criadas / alteradas | Garantias de integridade / Triggers |
|---|---|---|
| `001_initial_schema.sql` | `audit_log` | Fundação de auditoria |
| `002_products_stock.sql` | `categories`, `products`, `stock_movements` | `UNIQUE COLLATE NOCASE` em nome de categoria e SKU; triggers bloqueando `UPDATE`/`DELETE` em `stock_movements` |
| `003_customers_orders.sql` | `customers`, `orders`, `order_items` | Consistência pessoa×documento, contato obrigatório, endereço completo, triggers impedindo alteração de `order_items` fora de `draft` |
| `004_sales_payments.sql` | `sequences`, `sales`, `sale_items`, `payments` | Índice parcial único impedindo estorno duplicado (`ux_stock_movements_reversal`); triggers de imutabilidade em `sales` (`DELETE`), `sale_items` e `payments`; bloqueio de pagamento em venda cancelada |
| `005_rentals.sql` | `rental_items`, `rentals`, `rental_lines`, `rental_return_events`, recriação de `payments` | `payments` passa a aceitar `sale_id` **ou** `rental_id` (XOR); triggers de imutabilidade em `rental_return_events` e `payments`; bloqueio de pagamento em locação cancelada |
| `006_deliveries.sql` | `deliverers`, `deliveries`, `delivery_status_history`, `delivery_schedules`, `delivery_assignments` | Índice parcial único para 1 entregador ativo por entrega (`ux_delivery_active_assignment`); triggers de imutabilidade no histórico, encerramento único de atribuições e bloqueio de entregador inativo |
| `007_cash_flow.sql` | `cash_accounts`, `cash_categories`, `cash_movements` | Seed inicial (3 contas + 10 categorias); `CHECK` de consistência tipo×direção×categoria×origem; índices parciais únicos para origem de pagamento e par de transferência; triggers bloqueando `UPDATE`/`DELETE` em `cash_movements` |
| `008_multiuser_security_concurrency.sql` | `users`, `sessions`, `idempotency_keys`; colunas `version` (11 tabelas), `user_id`/`entity_uuid` (`audit_log`), `created_by` (5 tabelas transacionais) | Autenticação, sessões revogáveis, idempotência persistente, controle otimista de concorrência (`version >= 1`) e rastreabilidade de autoria |
| `009_issuer.sql` | `issuer` | Cadastro do emitente (PJ/PF, endereço, contato, logo, responsável e campos fiscais opcionais) |

### 5.4. Configuração, Logs e Backup (`config.rs`, `logging.rs`, `backup.rs`)
- **Resolução de pasta (`AppConfig::local_default`)**: testa escrita real (`.teste-escrita`) em `<exe_dir>\Dados`; em caso de falha, usa `%LOCALAPPDATA%\GestaoComercial\data` (ou `dados`).
- **Migração legada (`migrate_legacy_database`)**: copia `gestao_comercial.db` (e `-wal`/`-shm`) de `%LOCALAPPDATA%\GestaoComercial\data` na primeira execução com pasta nova vazia.
- **Logs (`logging::init`)**: `tracing_appender::rolling::daily` + `non_blocking` em `<DADOS>\logs\gestao_comercial.log.*` com `Level::INFO` e hook de `std::panic` em `main.rs`.
- **Backup (`backup.rs`)**:
  - Snapshots consistentes via `VACUUM INTO` (não sobrescreve arquivo no mesmo segundo).
  - Automáticos: prefixo `auto-`, 1 por dia na inicialização, validados por `PRAGMA integrity_check` e `user_version`, com retenção de `AUTO_RETENTION = 30`.
  - Manuais: prefixo `backup-`, nunca removidos pela retenção.
  - Restauração em duas etapas: `stage_restore` grava `<db>.restaurar`; `apply_pending_restore` roda no boot antes de abrir o banco e renomeia o banco atual (e `-wal`/`-shm`) para `gestao_comercial.antes-restauracao-AAAAMMDD-HHMMSS.db`.

---

## 6. Servidor HTTP/SSE e Bandeja do Sistema (`crates/server/`)

### 6.1. API REST e SSE v1 (`routes.rs`, `routes_extended.rs`, `auth.rs`, `idempotency.rs`)
- **Saúde e Autenticação**: `GET /api/v1/health`, `POST /api/v1/auth/login`, `POST /api/v1/auth/logout`, `GET /api/v1/auth/me`, `POST /api/v1/auth/change-password`.
- **Eventos em Tempo Real (SSE)**: `GET /api/v1/events` (envia `ServerEvent` em JSON com `keep-alive` `ping` a cada 15 s; aceita token via header `Authorization: Bearer` ou query `?token=`).
- **Usuários (Admin)**: `GET/POST /api/v1/users`, `PATCH /api/v1/users/:id/active`.
- **Catálogo e Estoque**: `/api/v1/categories`, `/api/v1/products`, `/api/v1/products/:id/movements`, `/api/v1/stock/movements`.
- **Clientes, Pedidos, Vendas e Pagamentos**: `/api/v1/customers`, `/api/v1/orders`, `/api/v1/orders/:id/items`, `/api/v1/orders/:id/confirm`, `/api/v1/orders/:id/cancel`, `/api/v1/sales`, `/api/v1/sales/:id/complete`, `/api/v1/sales/:id/cancel`, `/api/v1/sales/:id/payments`.
- **Locações**: `/api/v1/rentals`, `/api/v1/rentals/:id/cancel`, `/api/v1/rentals/:id/payments`.
- **Logística**: `/api/v1/deliverers`, `/api/v1/deliveries`, `/api/v1/deliveries/panel` e transições (`assign`, `depart`, `complete`, `fail`, `cancel`).
- **Fluxo de Caixa, Relatórios e Emitente**: `/api/v1/cash/{accounts,balances,categories,movements,income,expense,transfer,summary}`, `/api/v1/reports/:slug` e `GET/PUT /api/v1/issuer`.
- **Backups (Admin)**: `GET/POST /api/v1/admin/backups`.
- **Idempotência**: operações críticas de escrita aceitam header `Idempotency-Key` (UUIDv7), armazenando status e corpo em `idempotency_keys` para replay seguro em caso de reenvio por falha de rede.

### 6.2. Ciclo de Vida (`lib.rs`) e Bandeja do Sistema (`tray.rs`, `main.rs`, `build.rs`)
- **`RunningServer`** encapsula o servidor HTTP em execução com `start`, `create_backup`, `stop` e `create_offline_backup`.
- **Shutdown gracioso sem travamento**: um canal `tokio::sync::watch<bool>` em `AppState` encerra imediatamente todos os streams SSE ativos quando `stop()` é chamado, permitindo que `axum::serve(...).with_graceful_shutdown(...)` feche a porta de forma limpa (com timeout de segurança de 3 s).
- **Sem console em release**: `crates/server/src/main.rs` aplica `#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]` e `crates/server/build.rs` embute `assets/icon.ico` no executável via `winres`.
- **Bandeja do Sistema (`tray.rs`)**: executa o loop `winit` na thread principal com `tray-icon` e um supervisor Tokio em segundo plano para comandos assíncronos (`Start`, `Stop`, `Restart`, `Backup`, `ShutdownAndExit`), mantendo a interface da bandeja sempre responsiva e exibindo confirmações/erros em diálogos nativos (`rfd`). O modo headless pode ser ativado com `--headless` ou `GESTAO_SERVER_HEADLESS=1`.

---

## 7. Cliente Desktop e Apresentação (`crates/client/` e `ui/`)

- **`terminal_config.rs`**: descobre o endereço do servidor (`GESTAO_SERVER_URL` > `terminal.conf` ao lado do executável > modo local autônomo).
- **`presentation/login.rs`**: janela Slint de autenticação no servidor quando em modo multi-usuário.
- **`api_client.rs`**: cliente HTTP/SSE assíncrono (`ApiClient`) que envia `Authorization: Bearer` e `Idempotency-Key`, e monitora o stream `GET /api/v1/events` via `listen_events_with_status`, emitindo `ConnectionState` (`Connected`, `Offline`, `SessionExpired`) com timeout de leitura de 25 s (compatível com o keep-alive de 15 s) e reconexão automática a cada 2–5 s.
- **`ui/components.slint`**: define structs compartilhadas, tema (`global Theme`), componentes reutilizáveis (`Card`, `StatCard`, `HelpLabel` com tooltip, `ActionButton`, `InfoRow`, `TableHead`, `ListRow`, etc.) e componentes estruturais do shell (`Sidebar`, `OfflineBanner`, `MessageBanner`).
- **`ui/views/`**: contém um arquivo `.slint` dedicado para cada tela (`dashboard.slint`, `orders.slint`, `sales.slint`, `payments.slint`, `customers.slint`, `cash_flow.slint`, `products.slint`, `stock.slint`, `rentals.slint`, `rental_items.slint`, `deliveries.slint`, `deliverers.slint`, `reports.slint`, `settings.slint` e `login.slint`), cada qual com interface explícita de propriedades e callbacks.
- **`ui/app.slint`**: atua como raiz de composição da interface (`MainWindow`), mantém o contrato de propriedades/callbacks com `presentation/app.rs`, renderiza o shell (`Sidebar`, `OfflineBanner` persistente em `root.is-multiuser && root.server-offline`, `MessageBanner`), roteia entre as telas em `ui/views/` e reexporta `LoginWindow` e as structs compartilhadas.
- **`presentation/app.rs`**: conecta callbacks de `MainWindow` ao `Controller` (`Rc<RefCell<Controller>>`), gerencia recarga seletiva da tela ativa (`refresh_page`) e integra os eventos SSE e mudanças de estado de conexão à UI via `slint::invoke_from_event_loop`.
- **`presentation/controller.rs`, `controller/{pdv,logistics,cash_flow,issuer,reports,settings}.rs` e `format.rs`**: adaptam entradas de formulário para os casos de uso e formatam resultados para os modelos Slint (testáveis sem abrir janela gráfica).
- **`presentation/receipt.rs` e `presentation/rental_term.rs`**: geração de documentos HTML prontos para impressão no navegador padrão — comprovantes de venda (80 mm / A4) em `<DADOS>\recibos\` e **Termo de Responsabilidade de Locação** (A4, para assinatura do cliente com dados do locatário, itens, período e cláusulas de conservação/ressarcimento) em `<DADOS>\termos\`.

---

## 8. Estratégia de Testes

As regras de negócio, casos de uso, persistência SQLite, concorrência multi-usuário, ciclo de vida do servidor e controladores de tela são testados sem abrir janela gráfica, usando SQLite em memória/temporário e `Clock` determinístico:

- **`crates/core`** (testes unitários + 6 suítes de integração):
  - Unitários: `Money`, `TaxId`, `normalize_phone`, `search_key`, `Product`, `StockOperation`, `Customer`, `Order`, `Sale`, `Payment`, `RentalItem`, `Rental`, `Delivery`, `CashFlow` (`CashAccount`, `CashMovement`, transferências), `User`/`Actor` e `migrations`.
  - Integração (`crates/core/tests/`): `foundation.rs`, `inventory.rs`, `commercial.rs`, `sales.rs`, `rentals.rs`, `deliveries.rs`.
- **`crates/server`** (2 suítes de integração):
  - `lifecycle.rs`: início do servidor, health check, backup online, parada graciosa com liberação imediata da porta, backup offline e reinício na mesma porta.
  - `multiuser_concurrency.rs`: concorrência de vendas sobre último item em estoque (10 simultâneas, apenas 1 vence), concorrência de reservas de locação sem overbooking, pagamentos concorrentes com replay de `Idempotency-Key`, optimistic locking rejeitando `version` obsoleta, RBAC (`admin`/`manager`/`operator`), rotas estendidas e broadcast SSE entre terminais.
- **`crates/client`** (testes unitários de formatação + 5 suítes de integração):
  - `presentation/format.rs` (5): parse/formatação monetária e inteiros.
  - `cash_flow.rs` (9), `commercial_screens.rs` (10), `logistics_screens.rs` (4), `presentation.rs` (14), `reports_settings.rs` (19): fluxos completos pelo `Controller`, relatórios, CSV e backup/restauração.

---

## 9. Decisões e Pontos de Atenção Arquiteturais

1. **Consultas e atualização da interface**: a recarga de telas é restrita à página ativa (`refresh_page`), e pontos críticos utilizam consultas em lote em uma única unidade de trabalho (`Sales::list_summaries`, `Rentals::list_summaries`, `Rentals::total_available`, `DeliveryRepository::active_assignments` e `ReportRepository::stock_movements_between`).
2. **Concorrência SQLite em rede local**: o uso de WAL + `SqlitePool` (1 writer serializado + 6 readers paralelos) + `BEGIN IMMEDIATE` + optimistic locking (`version`) + idempotência (`Idempotency-Key`) oferece consistência ACID forte sem exigir um servidor de banco externo.
3. **Modularização da UI**: a interface Slint foi modularizada em `ui/components.slint` (recursos compartilhados), `ui/views/*.slint` (uma tela por arquivo) e `ui/app.slint` (shell e roteamento). No lado Rust, `crates/client/src/presentation/app.rs` ainda concentra a ligação dos callbacks de todas as telas e pode ser dividido em módulos por contexto em evoluções futuras.
