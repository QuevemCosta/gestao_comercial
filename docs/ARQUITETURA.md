# Documentação Técnica e Arquitetura — Gestão Comercial

Este documento descreve a arquitetura, o modelo de domínio, as regras de negócio, a modelagem de banco de dados, a infraestrutura e a estratégia de testes do **Gestão Comercial** (`v1.0.0`).

---

## 1. Visão Geral da Arquitetura

O sistema segue uma **arquitetura em camadas inspirada em Clean/Hexagonal Architecture**, mantendo o núcleo de negócio desacoplado de SQLite e da interface Slint. Além disso, a biblioteca adota `#![deny(unsafe_code)]` em `src/lib.rs`, garantindo segurança de memória estrita em todo o código da aplicação.

```mermaid
flowchart TD
    Main["main.rs (Bootstrap)"] --> Infra["infrastructure (SQLite, Config, Backup, Logs)"]
    Main --> Pres["presentation (Slint UI + Controller)"]
    Pres --> App["application (Casos de Uso + UnitOfWork)"]
    Pres --> Domain["domain (Entidades, VOs, Regras, Contratos)"]
    Pres -.-> Infra
    App --> Domain
    Infra --> Domain
    Infra --> App
```

### Responsabilidades por camada

| Camada | Diretório | Responsabilidade | Restrições |
|---|---|---|---|
| **Domain** | `src/domain/` | Entidades, objetos de valor, erros de domínio, invariantes e traits de repositório | Sem SQL, sem `rusqlite`, sem `slint` |
| **Application** | `src/application/` | Casos de uso transacionais, orquestração entre agregados, `Clock` e `Transactor`/`UnitOfWork` | Sem SQL direto e sem detalhes de UI |
| **Infrastructure** | `src/infrastructure/` | Implementação SQLite dos repositórios, `Database`, `SqliteUnitOfWork`, migrações, backup, config e logs | Implementa os traits definidos em `domain` e `application` |
| **Presentation** | `src/presentation/` e `ui/` | Janela Slint, componentes visuais, parse/formatação de campos e `Controller` | Sem regras de negócio nem SQL |

> **Nota sobre o acoplamento `presentation → infrastructure`**: `Controller` recebe `Database` e `AppConfig` por injeção (`Controller::with_config` via `presentation::run`), evitando depender de caminhos globais fixos. Os módulos `controller/settings.rs` e `controller/reports.rs` utilizam essa configuração para backup, restauração e diretório de exportações.

---

## 2. Stack Tecnológica

Definida em `Cargo.toml` (Edition 2021):

- **Interface gráfica**: `slint = "1.8"` + `slint-build = "1.8"` (compilação estática de `ui/app.slint` em `build.rs`).
- **Persistência**: `rusqlite = "0.32"` com features `bundled` (SQLite embutido) e `functions` (registro da função escalar `search_key`).
- **Datas e identificadores**: `chrono = "0.4"` (`NaiveDate` / `NaiveDateTime` em horário local) e `uuid = "1"` com feature `v7` (UUIDv7 ordenável no tempo).
- **Normalização textual**: `unicode-normalization = "0.1"` (decomposição NFD para buscas sem acentos).
- **Erros e observabilidade**: `thiserror = "2"`, `anyhow = "1"`, `tracing = "0.1"`, `tracing-subscriber = "0.3"`, `tracing-appender = "0.2"`.
- **Integração Windows**: `directories = "5"` (fallback de pasta de dados) e `winres = "0.1"` (embutimento de `assets/icon.ico` e metadados do executável).
- **Perfil release**: `lto = true`, `codegen-units = 1`, `strip = true`.

---

## 3. Camada de Domínio (`src/domain/`)

### 3.1. Objetos de Valor e Utilitários

- **`Money`** (`value_objects/money.rs`): encapsula `i64` representando **centavos**. Não implementa `Add`/`Sub` diretamente; expõe `checked_add`, `checked_sub` e `checked_mul_qty` retornando `Result<Money, DomainError>` para evitar overflow silencioso. Formatação `Display` no padrão brasileiro (`R$ 1.234,56`).
- **`TaxId`** (`document.rs`): valida CPF (11 dígitos) e CNPJ (14 dígitos) com cálculo de dígitos verificadores e rejeição de sequências repetidas; armazena apenas dígitos.
- **`normalize_phone`** (`contact.rs`): normaliza telefones brasileiros para 10 ou 11 dígitos (remove pontuação e prefixo de país `+55` quando presente).
- **`Address`** (`customer.rs`): exige os três campos preenchidos (`logradouro`, `bairro`, `cidade`) ou nenhum.
- **`Period`** (`rental.rs`): intervalo semiaberto `[start, end)` com invariante `end > start` e detecção de sobreposição `a.start < b.end && b.start < a.end` (períodos adjacentes que apenas se tocam não conflitam).
- **`search_key`** (`text.rs`): converte texto para minúsculas removendo diacríticos via decomposição Unicode NFD (`"Cadeira Giratória"` → `"cadeira giratoria"`).

### 3.2. Entidades e Regras de Negócio Principais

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
  - **Projeção simples**: o resumo lê saldos pendentes de vendas e locações não canceladas para exibir *A receber* e *Projeção simples* (`saldo consolidado + a receber`), sem duplicar responsabilidades de Contas a Receber.

---

## 4. Camada de Aplicação (`src/application/`)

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
| `unit_of_work.rs` | `Transactor` / `UnitOfWork` | Abstração transacional agregando os 17 traits de repositório |
| `clock.rs` | `Clock` / `SystemClock` | Abstração de relógio para controle determinístico de tempo nos testes |
| `error.rs` | `AppError` | Erros de caso de uso (`Validation`, `NotFound`, `Conflict`, `Storage`) sem vazamento de erros SQLite |

---

## 5. Camada de Infraestrutura (`src/infrastructure/`)

### 5.1. Banco de Dados e Transações (`database.rs`, `migrations.rs`)
- Conexão única via `Database::open` (arquivo em modo `WAL`) ou `Database::open_in_memory` (testes).
- Pragmas aplicados na abertura: `PRAGMA foreign_keys = ON` (verificado explicitamente), `PRAGMA synchronous = NORMAL`, `busy_timeout = 5s`.
- Registra a função escalar determinística `search_key(texto)` no SQLite para buscas sem acentos/maiúsculas.
- `SqliteUnitOfWork` abre transações com `TransactionBehavior::Immediate` (`BEGIN IMMEDIATE`); ao sofrer drop sem `commit()`, o rollback é automático.
- Atualizações de estoque aplicam proteção otimista adicional (`WHERE id = ?1 AND stock_quantity = ?4`).

### 5.2. Esquema Relacional (`migrations/001` a `007`)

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

### 5.3. Configuração, Logs e Backup (`config.rs`, `logging.rs`, `backup.rs`)
- **Resolução de pasta (`AppConfig::local_default`)**: testa escrita real (`.teste-escrita`) em `<exe_dir>\Dados`; em caso de falha, usa `%LOCALAPPDATA%\GestaoComercial\data` (ou `dados`).
- **Migração legada (`migrate_legacy_database`)**: copia `gestao_comercial.db` (e `-wal`/`-shm`) de `%LOCALAPPDATA%\GestaoComercial\data` na primeira execução com pasta nova vazia.
- **Logs (`logging::init`)**: `tracing_appender::rolling::daily` + `non_blocking` em `<DADOS>\logs\gestao_comercial.log.*` com `Level::INFO` e hook de `std::panic` em `main.rs`.
- **Backup (`backup.rs`)**:
  - Snapshots consistentes via `VACUUM INTO` (não sobrescreve arquivo no mesmo segundo).
  - Automáticos: prefixo `auto-`, 1 por dia na inicialização, validados por `PRAGMA integrity_check` e `user_version`, com retenção de `AUTO_RETENTION = 30`.
  - Manuais: prefixo `backup-`, nunca removidos pela retenção.
  - Restauração em duas etapas: `stage_restore` grava `<db>.restaurar`; `apply_pending_restore` roda no boot antes de abrir o banco e renomeia o banco atual (e `-wal`/`-shm`) para `gestao_comercial.antes-restauracao-AAAAMMDD-HHMMSS.db`.

---

## 6. Camada de Apresentação (`src/presentation/` e `ui/app.slint`)

- `ui/components.slint`: define structs compartilhadas, tema (`global Theme`) e componentes reutilizáveis (`Card`, `StatCard`, `HelpLabel` com tooltip, `ActionButton`, `InfoRow`, `TableHead`, `ListRow`, etc.).
- `ui/app.slint`: importa e reexporta os componentes/structs de `components.slint` e define `MainWindow` com navegação lateral de 17 telas.
- `src/presentation/app.rs`: conecta os callbacks de `MainWindow` ao `Controller` compartilhado via `Rc<RefCell<Controller>>` e gerencia transições de abas e recarga seletiva apenas da tela ativa (`refresh_page`).
- `src/presentation/controller.rs`, `controller/logistics.rs`, `controller/cash_flow.rs`, `controller/reports.rs`, `controller/settings.rs`: adaptam entradas de formulário para os casos de uso e formatam resultados para os modelos Slint (testáveis sem abrir janela gráfica).
- `src/presentation/format.rs`: conversão monetária resiliente (`12,50`, `R$ 1.234,56`, `7`, `1.50`) e inteiros.

---

## 7. Estratégia de Testes

As regras de negócio, casos de uso, persistência SQLite e controladores de tela são testados sem iniciar a janela gráfica, utilizando `Database::open_in_memory()` e implementações de `Clock` fixo ou móvel:

- **Testes unitários em `src/` (69 testes)**: `Money`, `TaxId`, `normalize_phone`, `search_key`, `Product`, `StockOperation`, `Customer`, `Order`, `Sale`, `Payment`, `RentalItem`, `Rental`, `Delivery`, `CashFlow` (`CashAccount`, `CashMovement`, transferências), `migrations` e `format`.
- **Testes de integração em `tests/` (131 testes em 11 suítes)**:
  - `foundation.rs` (8): pragmas, WAL, migrações idempotentes, versão futura, rollback/commit.
  - `inventory.rs` (19): categorias, produtos, busca sem acento, escape de wildcards `LIKE`, estoque, triggers de imutabilidade e controle otimista de saldo.
  - `commercial.rs` (18): clientes, validações de documento/endereço e ciclo completo de pedidos.
  - `sales.rs` (14): confirmação atômica, numeração anual, cancelamento com estorno, pagamentos parciais/integrais e imutabilidade no banco.
  - `rentals.rs` (13): capacidade simultânea, períodos adjacentes, atrasos bloqueando disponibilidade, devoluções/danos/perdas, baixas auditadas e pagamentos.
  - `deliveries.rs` (15): entregadores, máquina de estados, agendas, painel, histórico imutável e bloqueio/cascata no cancelamento de vendas.
  - `cash_flow.rs` (9): seed inicial, contas, categorias, entradas/saídas/transferências vinculadas, imutabilidade no banco, integração automática com pagamentos de vendas e locações, agrupamento diário/semanal/mensal, projeção simples e exportação CSV pelo `Controller`.
  - `presentation.rs` (7), `commercial_screens.rs` (5), `logistics_screens.rs` (4): fluxos completos pelo `Controller` (incluindo exibição de saldo para produtos inativos e 15 indicadores do painel).
  - `reports_settings.rs` (19): geração dos relatórios, validação de períodos, exportação CSV, injeção de `AppConfig`, backup, ordenação cronológica mista, validação de corrupção e round-trip de restauração.

---

## 8. Decisões e Pontos de Atenção Arquiteturais

1. **Consultas e atualização da interface**: a recarga de telas é restrita à página ativa (`refresh_page`), e pontos críticos utilizam consultas em lote em uma única unidade de trabalho (`Sales::list_summaries`, `Rentals::list_summaries`, `Rentals::total_available`, `DeliveryRepository::active_assignments` e `ReportRepository::stock_movements_between`). Em bases muito extensas, consultas SQL agregadas e paginação nas listagens podem trazer ganhos adicionais.
2. **Modularização da UI**: `ui/app.slint` e `src/presentation/app.rs` concentram todas as telas em dois arquivos extensos; à medida que novas telas forem adicionadas, recomenda-se extrair `ui/components/` e `ui/views/`.
3. **Expansão futura**: como `domain` e `application` não dependem da UI, a exposição futura via API REST, interface web ou autenticação pode reutilizar integralmente os casos de uso e o `Transactor`, trocando ou complementando apenas a camada `presentation` e, se necessário, a implementação de persistência.
