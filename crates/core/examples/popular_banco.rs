use std::cell::Cell;
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{Duration, Local, NaiveDateTime, NaiveTime};
use gestao_comercial_core::application::cash_flow::CashFlow;
use gestao_comercial_core::application::catalog::Catalog;
use gestao_comercial_core::application::clock::Clock;
use gestao_comercial_core::application::customers::Customers;
use gestao_comercial_core::application::deliveries::{Deliveries, NewDeliveryInput};
use gestao_comercial_core::application::orders::{OrderItemInput, Orders};
use gestao_comercial_core::application::rentals::{RentalLineInput, Rentals, ReturnLineInput};
use gestao_comercial_core::application::sales::Sales;
use gestao_comercial_core::application::stock::StockControl;
use gestao_comercial_core::domain::cash_flow::CashCategoryKind;
use gestao_comercial_core::domain::customer::{Address, CustomerData, PersonType};
use gestao_comercial_core::domain::deliverer::DelivererData;
use gestao_comercial_core::domain::order::{OrderOrigin, ReceiveMode};
use gestao_comercial_core::domain::payment::PaymentMethod;
use gestao_comercial_core::domain::product::ProductData;
use gestao_comercial_core::domain::rental_item::RentalItemData;
use gestao_comercial_core::domain::value_objects::Money;
use gestao_comercial_core::infrastructure::auth_store;
use gestao_comercial_core::infrastructure::database::Database;
use gestao_comercial_protocol::Role;

struct ScriptClock(Cell<NaiveDateTime>);

impl ScriptClock {
    fn new(now: NaiveDateTime) -> Self {
        Self(Cell::new(now))
    }

    fn set(&self, now: NaiveDateTime) {
        self.0.set(now);
    }
}

impl Clock for ScriptClock {
    fn now(&self) -> NaiveDateTime {
        self.0.get()
    }
}

struct Config {
    db_path: PathBuf,
    reset: bool,
}

fn parse_args() -> Result<Config, Box<dyn Error>> {
    let mut db_path: Option<PathBuf> = None;
    let mut reset = false;

    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--reset" | "--forcar" => reset = true,
            "-h" | "--help" => {
                println!(
                    "Uso: cargo run -p gestao-comercial-core --example popular_banco -- [--reset] [CAMINHO_DB]"
                );
                println!("  --reset   Remove o banco existente antes de criar os dados de teste.");
                println!("  CAMINHO_DB  Caminho do arquivo SQLite (padrão: dados/gestao_comercial_teste.db).");
                std::process::exit(0);
            }
            other if other.starts_with('-') => {
                return Err(format!("opção desconhecida: {other}").into());
            }
            path => {
                db_path = Some(PathBuf::from(path));
            }
        }
    }

    Ok(Config {
        db_path: db_path.unwrap_or_else(|| PathBuf::from("dados/gestao_comercial_teste.db")),
        reset,
    })
}

fn remove_sqlite_files(path: &Path) -> Result<(), Box<dyn Error>> {
    for suffix in ["", "-wal", "-shm"] {
        let candidate = if suffix.is_empty() {
            path.to_path_buf()
        } else {
            PathBuf::from(format!("{}{}", path.display(), suffix))
        };
        if candidate.exists() {
            fs::remove_file(&candidate)?;
        }
    }
    Ok(())
}

fn at_day(base: NaiveDateTime, days_offset: i64, hour: u32, minute: u32) -> NaiveDateTime {
    let date = base.date() + Duration::days(days_offset);
    let time = NaiveTime::from_hms_opt(hour, minute, 0).expect("horário válido");
    NaiveDateTime::new(date, time)
}

fn main() -> Result<(), Box<dyn Error>> {
    let config = parse_args()?;

    if config.db_path.exists() {
        if config.reset {
            remove_sqlite_files(&config.db_path)?;
        } else {
            return Err(format!(
                "O arquivo '{}' já existe. Passe --reset para recriá-lo do zero ou informe outro caminho.",
                config.db_path.display()
            )
            .into());
        }
    }

    let now = Local::now().naive_local();
    let clock = ScriptClock::new(at_day(now, -14, 8, 30));

    let mut db = Database::open(&config.db_path)?;

    // 1. Usuários (Admin, Gerente e Operador)
    let admin = auth_store::ensure_bootstrap_admin(
        db.connection_mut(),
        "admin",
        "Administrador",
        "admin123",
        clock.now(),
    )?
    .expect("admin inicial criado");

    let _gerente = auth_store::create_user(
        db.connection_mut(),
        "gerente",
        "Mariana Costa (Gerente)",
        "gerente123",
        Role::Manager,
        clock.now(),
    )?;

    let _operador = auth_store::create_user(
        db.connection_mut(),
        "operador",
        "Lucas Ferreira (Operador)",
        "operador123",
        Role::Operator,
        clock.now(),
    )?;

    let actor_id = admin.id();

    db.with_actor(Some(actor_id), |db| -> Result<(), Box<dyn Error>> {
        // 2. Categorias e Produtos
        let cat_mobiliario = Catalog::new(&mut *db, &clock).create_category("Mobiliário")?;
        let cat_descartaveis = Catalog::new(&mut *db, &clock).create_category("Descartáveis")?;
        let cat_bebidas = Catalog::new(&mut *db, &clock).create_category("Bebidas e Gelo")?;
        let cat_eventos = Catalog::new(&mut *db, &clock).create_category("Artigos para Eventos")?;

        let products_spec = [
            ("CAD-001", "Cadeira Plástica Branca", "Cadeira reforçada até 150kg", Some(cat_mobiliario.id()), 2_400, 4_500, 10, "un", 45),
            ("MES-001", "Mesa Plástica Quadrada 70x70", "Mesa empilhável branca", Some(cat_mobiliario.id()), 4_800, 8_900, 5, "un", 18),
            ("MES-002", "Mesa Dobrável 1,80m", "Tampo em polietileno alta densidade", Some(cat_mobiliario.id()), 14_500, 26_900, 3, "un", 2), // estoque baixo
            ("DSC-001", "Copo Descartável 200ml (100un)", "Pacote com 100 unidades", Some(cat_descartaveis.id()), 380, 750, 20, "pct", 60),
            ("DSC-002", "Prato Descartável Raso (10un)", "Pacote com 10 unidades", Some(cat_descartaveis.id()), 220, 490, 15, "pct", 8), // estoque baixo
            ("DSC-003", "Guardanapo Folha Simples (50un)", "Pacote econômico", Some(cat_descartaveis.id()), 190, 420, 10, "pct", 0), // zerado
            ("BEB-001", "Gelo em Cubos 5kg", "Saco filtrado 5kg", Some(cat_bebidas.id()), 450, 1_100, 15, "sc", 40),
            ("BEB-002", "Água Mineral 500ml (Fardo 12un)", "Sem gás", Some(cat_bebidas.id()), 900, 1_800, 10, "fd", 25),
            ("EVT-001", "Toalha TNT Branca 2m x 1,4m", "Acabamento liso para mesa", Some(cat_eventos.id()), 650, 1_490, 10, "un", 30),
            ("EVT-002", "Balão Látex N9 Sortido (50un)", "Cores variadas para festa", Some(cat_eventos.id()), 790, 1_650, 8, "pct", 22),
        ];

        let mut products = Vec::new();
        for (sku, name, desc, cat_id, buy, sell, min_stock, unit, initial_stock) in products_spec {
            let p = Catalog::new(&mut *db, &clock).create_product(ProductData {
                sku: sku.to_owned(),
                name: name.to_owned(),
                description: desc.to_owned(),
                category_id: cat_id,
                purchase_price: Money::from_cents(buy),
                sale_price: Money::from_cents(sell),
                min_stock,
                unit: unit.to_owned(),
            })?;
            if initial_stock > 0 {
                StockControl::new(&mut *db, &clock).register_entry(
                    p.id(),
                    initial_stock,
                    "Estoque inicial de teste",
                )?;
            }
            products.push(p);
        }

        // Ajuste/saída extra de estoque para histórico
        clock.set(at_day(now, -12, 10, 0));
        StockControl::new(&mut *db, &clock).register_exit(
            products[6].id(),
            3,
            "Degelo / perda operacional",
        )?;

        // 3. Clientes (PF e PJ com CPF/CNPJ válidos)
        clock.set(at_day(now, -13, 9, 0));
        let cli_ana = Customers::new(&mut *db, &clock).register(CustomerData {
            person_type: PersonType::Individual,
            name: "Ana Paula Lima".to_owned(),
            document: Some("52998224725".to_owned()),
            phone: Some("85991234567".to_owned()),
            whatsapp: Some("85991234567".to_owned()),
            address: Some(Address::new("Rua das Flores, 120", "Aldeota", "Fortaleza")?),
            notes: "Cliente frequente de eventos".to_owned(),
        })?;

        let cli_carlos = Customers::new(&mut *db, &clock).register(CustomerData {
            person_type: PersonType::Individual,
            name: "Carlos Eduardo Souza".to_owned(),
            document: Some("11144477735".to_owned()),
            phone: Some("85988776655".to_owned()),
            whatsapp: Some("85988776655".to_owned()),
            address: Some(Address::new("Av. Beira Mar, 450, Ap 302", "Meireles", "Fortaleza")?),
            notes: String::new(),
        })?;

        let cli_juliana = Customers::new(&mut *db, &clock).register(CustomerData {
            person_type: PersonType::Individual,
            name: "Juliana Mendes Rocha".to_owned(),
            document: None,
            phone: Some("85997654321".to_owned()),
            whatsapp: Some("85997654321".to_owned()),
            address: Some(Address::new("Rua João Cordeiro, 890", "Centro", "Fortaleza")?),
            notes: "Prefere entrega pela manhã".to_owned(),
        })?;

        let cli_buffet = Customers::new(&mut *db, &clock).register(CustomerData {
            person_type: PersonType::Company,
            name: "Buffet Sabor & Festa Ltda".to_owned(),
            document: Some("11222333000181".to_owned()),
            phone: Some("8532245500".to_owned()),
            whatsapp: Some("85999881122".to_owned()),
            address: Some(Address::new("Av. Washington Soares, 2100", "Edson Queiroz", "Fortaleza")?),
            notes: "Faturamento mensal / locações grandes".to_owned(),
        })?;

        let cli_escola = Customers::new(&mut *db, &clock).register(CustomerData {
            person_type: PersonType::Company,
            name: "Colégio Horizonte S/A".to_owned(),
            document: Some("11444777000161".to_owned()),
            phone: Some("8532619090".to_owned()),
            whatsapp: None,
            address: Some(Address::new("Rua Barbosa de Freitas, 700", "Dionísio Torres", "Fortaleza")?),
            notes: "Eventos escolares".to_owned(),
        })?;

        // 4. Entregadores
        let ent_joao = Deliveries::new(&mut *db, &clock).register_deliverer(DelivererData {
            name: "João Pedro Almeida".to_owned(),
            phone: "85994443322".to_owned(),
            document: Some("52998224725".to_owned()),
            notes: "Fiorino branca - placa OUX-1234".to_owned(),
        })?;

        let ent_marcos = Deliveries::new(&mut *db, &clock).register_deliverer(DelivererData {
            name: "Marcos Vinícius Dias".to_owned(),
            phone: "85993332211".to_owned(),
            document: Some("11144477735".to_owned()),
            notes: "Moto baú para entregas rápidas".to_owned(),
        })?;

        // 5. Pedidos, Vendas, Pagamentos e Entregas em datas variadas
        // Venda 1 (há 10 dias): paga integralmente no PIX + entrega concluída
        clock.set(at_day(now, -10, 9, 15));
        let o1 = Orders::new(&mut *db, &clock).create(
            cli_buffet.id(),
            OrderOrigin::Whatsapp,
            ReceiveMode::Delivery,
            None,
        )?;
        Orders::new(&mut *db, &clock).set_items(
            o1.id(),
            vec![
                OrderItemInput { product_id: products[0].id(), quantity: 10, unit_price: products[0].data().sale_price, discount: Money::ZERO },
                OrderItemInput { product_id: products[3].id(), quantity: 5, unit_price: products[3].data().sale_price, discount: Money::ZERO },
            ],
        )?;
        let s1 = Sales::new(&mut *db, &clock).confirm_order(o1.id())?;
        Sales::new(&mut *db, &clock).register_payment(s1.id(), PaymentMethod::Pix, s1.total()?, "PIX confirmado")?;
        Sales::new(&mut *db, &clock).complete(s1.id())?;
        let d1 = Deliveries::new(&mut *db, &clock).create_for_order(
            o1.id(),
            NewDeliveryInput {
                contact_phone: "85999881122".to_owned(),
                fee: Money::from_cents(2_500),
                notes: "Entregar na portaria de serviço".to_owned(),
                scheduled_for: Some(at_day(now, -10, 14, 0)),
            },
        )?;
        Deliveries::new(&mut *db, &clock).assign(d1.id(), ent_joao.id())?;
        clock.set(at_day(now, -10, 13, 45));
        Deliveries::new(&mut *db, &clock).depart(d1.id())?;
        clock.set(at_day(now, -10, 14, 20));
        Deliveries::new(&mut *db, &clock).complete(d1.id(), "Porteiro José", "Tudo conferido")?;

        // Venda 2 (há 5 dias): paga parcialmente em Dinheiro + entrega marcada como não entregue
        clock.set(at_day(now, -5, 11, 0));
        let o2 = Orders::new(&mut *db, &clock).create(
            cli_juliana.id(),
            OrderOrigin::InPerson,
            ReceiveMode::Delivery,
            None,
        )?;
        Orders::new(&mut *db, &clock).set_items(
            o2.id(),
            vec![
                OrderItemInput { product_id: products[1].id(), quantity: 2, unit_price: products[1].data().sale_price, discount: Money::ZERO },
                OrderItemInput { product_id: products[8].id(), quantity: 4, unit_price: products[8].data().sale_price, discount: Money::ZERO },
            ],
        )?;
        let s2 = Sales::new(&mut *db, &clock).confirm_order(o2.id())?;
        Sales::new(&mut *db, &clock).register_payment(s2.id(), PaymentMethod::Cash, Money::from_cents(10_000), "Entrada em dinheiro")?;
        let d2 = Deliveries::new(&mut *db, &clock).create_for_order(
            o2.id(),
            NewDeliveryInput {
                contact_phone: "85997654321".to_owned(),
                fee: Money::from_cents(1_500),
                notes: "Ligar ao chegar".to_owned(),
                scheduled_for: Some(at_day(now, -5, 16, 0)),
            },
        )?;
        Deliveries::new(&mut *db, &clock).assign(d2.id(), ent_marcos.id())?;
        clock.set(at_day(now, -5, 15, 50));
        Deliveries::new(&mut *db, &clock).depart(d2.id())?;
        clock.set(at_day(now, -5, 16, 30));
        Deliveries::new(&mut *db, &clock).fail(d2.id(), "Destinatário ausente no local")?;

        // Venda 3 (há 2 dias): cancelada para testar histórico e estorno
        clock.set(at_day(now, -2, 15, 0));
        let o3 = Orders::new(&mut *db, &clock).create(
            cli_carlos.id(),
            OrderOrigin::Other,
            ReceiveMode::Pickup,
            None,
        )?;
        Orders::new(&mut *db, &clock).set_items(
            o3.id(),
            vec![OrderItemInput { product_id: products[9].id(), quantity: 3, unit_price: products[9].data().sale_price, discount: Money::ZERO }],
        )?;
        let s3 = Sales::new(&mut *db, &clock).confirm_order(o3.id())?;
        Sales::new(&mut *db, &clock).cancel(s3.id(), "Cliente desistiu da compra")?;

        // Venda 4 (HOJE): retirada no balcão paga no Cartão de Crédito
        clock.set(at_day(now, 0, 9, 10));
        let o4 = Orders::new(&mut *db, &clock).create(
            cli_ana.id(),
            OrderOrigin::InPerson,
            ReceiveMode::Pickup,
            None,
        )?;
        Orders::new(&mut *db, &clock).set_items(
            o4.id(),
            vec![
                OrderItemInput { product_id: products[6].id(), quantity: 6, unit_price: products[6].data().sale_price, discount: Money::ZERO },
                OrderItemInput { product_id: products[7].id(), quantity: 4, unit_price: products[7].data().sale_price, discount: Money::ZERO },
            ],
        )?;
        let s4 = Sales::new(&mut *db, &clock).confirm_order(o4.id())?;
        Sales::new(&mut *db, &clock).register_payment(s4.id(), PaymentMethod::CreditCard, s4.total()?, "3x sem juros")?;
        Sales::new(&mut *db, &clock).complete(s4.id())?;

        // Venda 5 (HOJE): entrega em andamento, pagamento pendente
        clock.set(at_day(now, 0, 10, 0));
        let o5 = Orders::new(&mut *db, &clock).create(
            cli_escola.id(),
            OrderOrigin::Whatsapp,
            ReceiveMode::Delivery,
            None,
        )?;
        Orders::new(&mut *db, &clock).set_items(
            o5.id(),
            vec![
                OrderItemInput { product_id: products[3].id(), quantity: 10, unit_price: products[3].data().sale_price, discount: Money::from_cents(500) },
                OrderItemInput { product_id: products[4].id(), quantity: 4, unit_price: products[4].data().sale_price, discount: Money::ZERO },
            ],
        )?;
        let _s5 = Sales::new(&mut *db, &clock).confirm_order(o5.id())?;
        let d5 = Deliveries::new(&mut *db, &clock).create_for_order(
            o5.id(),
            NewDeliveryInput {
                contact_phone: "8532619090".to_owned(),
                fee: Money::from_cents(2_000),
                notes: "Entregar na secretaria".to_owned(),
                scheduled_for: Some(at_day(now, 0, 14, 0)),
            },
        )?;
        Deliveries::new(&mut *db, &clock).assign(d5.id(), ent_joao.id())?;
        Deliveries::new(&mut *db, &clock).depart(d5.id())?;

        // Venda 6 (HOJE): entrega aguardando entregador (paga no débito)
        clock.set(at_day(now, 0, 10, 30));
        let o6 = Orders::new(&mut *db, &clock).create(
            cli_carlos.id(),
            OrderOrigin::Whatsapp,
            ReceiveMode::Delivery,
            None,
        )?;
        Orders::new(&mut *db, &clock).set_items(
            o6.id(),
            vec![OrderItemInput { product_id: products[0].id(), quantity: 4, unit_price: products[0].data().sale_price, discount: Money::ZERO }],
        )?;
        let s6 = Sales::new(&mut *db, &clock).confirm_order(o6.id())?;
        Sales::new(&mut *db, &clock).register_payment(s6.id(), PaymentMethod::DebitCard, s6.total()?, "Débito na loja")?;
        let _d6 = Deliveries::new(&mut *db, &clock).create_for_order(
            o6.id(),
            NewDeliveryInput {
                contact_phone: "85988776655".to_owned(),
                fee: Money::from_cents(1_800),
                notes: "Deixar com porteiro se não atender".to_owned(),
                scheduled_for: Some(at_day(now, 0, 16, 30)),
            },
        )?;

        // Pedido 7 (rascunho em elaboração para testar no PDV)
        let o7 = Orders::new(&mut *db, &clock).create(
            cli_ana.id(),
            OrderOrigin::Whatsapp,
            ReceiveMode::Pickup,
            None,
        )?;
        Orders::new(&mut *db, &clock).set_items(
            o7.id(),
            vec![OrderItemInput { product_id: products[1].id(), quantity: 1, unit_price: products[1].data().sale_price, discount: Money::ZERO }],
        )?;

        // 6. Itens de Locação e Locações
        clock.set(at_day(now, -12, 8, 0));
        let loc_cadeira = Rentals::new(&mut *db, &clock).register_item(
            RentalItemData {
                name: "Cadeira Plástica Branca (Locação)".to_owned(),
                description: "Sem braço, higienizada".to_owned(),
                category: "Mobiliário".to_owned(),
                rental_price: Money::from_cents(400),
                notes: String::new(),
            },
            120,
        )?;
        let loc_mesa = Rentals::new(&mut *db, &clock).register_item(
            RentalItemData {
                name: "Mesa Plástica Redonda 4 Lugares".to_owned(),
                description: "Mesa desmontável".to_owned(),
                category: "Mobiliário".to_owned(),
                rental_price: Money::from_cents(1_500),
                notes: String::new(),
            },
            30,
        )?;
        let loc_tenda = Rentals::new(&mut *db, &clock).register_item(
            RentalItemData {
                name: "Tenda Piramidal 3x3m Branca".to_owned(),
                description: "Inclui estrutura metálica e lona".to_owned(),
                category: "Estruturas".to_owned(),
                rental_price: Money::from_cents(18_000),
                notes: "Montagem opcional".to_owned(),
            },
            6,
        )?;
        let loc_caixa = Rentals::new(&mut *db, &clock).register_item(
            RentalItemData {
                name: "Caixa Térmica 100L".to_owned(),
                description: "Ideal para bebidas em eventos".to_owned(),
                category: "Utensílios".to_owned(),
                rental_price: Money::from_cents(3_500),
                notes: String::new(),
            },
            10,
        )?;

        // Locação 1: concluída e quitada (há 8 dias)
        clock.set(at_day(now, -8, 9, 0));
        let r1 = Rentals::new(&mut *db, &clock).create(
            cli_ana.id(),
            at_day(now, -8, 10, 0),
            at_day(now, -6, 18, 0),
            Money::ZERO,
            vec![
                RentalLineInput { rental_item_id: loc_cadeira.id(), quantity: 20, unit_price: Money::from_cents(400) },
                RentalLineInput { rental_item_id: loc_mesa.id(), quantity: 5, unit_price: Money::from_cents(1_500) },
            ],
        )?;
        Rentals::new(&mut *db, &clock).register_payment(r1.id(), PaymentMethod::Pix, r1.total()?, "Quitado na reserva")?;
        clock.set(at_day(now, -8, 10, 15));
        Rentals::new(&mut *db, &clock).pick_up(r1.id())?;
        clock.set(at_day(now, -6, 17, 30));
        let r1_returns: Vec<ReturnLineInput> = r1
            .lines()
            .iter()
            .map(|l| ReturnLineInput {
                line_id: l.id(),
                returned: l.quantity(),
                damaged: 0,
                lost: 0,
                notes: "Devolvido em perfeito estado".to_owned(),
            })
            .collect();
        Rentals::new(&mut *db, &clock).register_return(r1.id(), r1_returns)?;

        // Locação 2: ativa e ATRASADA (devolução prevista para ontem)
        clock.set(at_day(now, -4, 14, 0));
        let r2 = Rentals::new(&mut *db, &clock).create(
            cli_carlos.id(),
            at_day(now, -3, 9, 0),
            at_day(now, -1, 18, 0),
            Money::ZERO,
            vec![
                RentalLineInput { rental_item_id: loc_caixa.id(), quantity: 2, unit_price: Money::from_cents(3_500) },
                RentalLineInput { rental_item_id: loc_cadeira.id(), quantity: 12, unit_price: Money::from_cents(400) },
            ],
        )?;
        Rentals::new(&mut *db, &clock).register_payment(r2.id(), PaymentMethod::Cash, Money::from_cents(5_000), "Sinal 50%")?;
        clock.set(at_day(now, -3, 9, 30));
        Rentals::new(&mut *db, &clock).pick_up(r2.id())?;

        // Locação 3: ativa no prazo (retirada hoje, devolução daqui a 2 dias)
        clock.set(at_day(now, 0, 8, 45));
        let r3 = Rentals::new(&mut *db, &clock).create(
            cli_buffet.id(),
            at_day(now, 0, 9, 0),
            at_day(now, 2, 18, 0),
            Money::from_cents(2_000),
            vec![
                RentalLineInput { rental_item_id: loc_tenda.id(), quantity: 2, unit_price: Money::from_cents(18_000) },
                RentalLineInput { rental_item_id: loc_mesa.id(), quantity: 8, unit_price: Money::from_cents(1_500) },
                RentalLineInput { rental_item_id: loc_cadeira.id(), quantity: 32, unit_price: Money::from_cents(400) },
            ],
        )?;
        Rentals::new(&mut *db, &clock).register_payment(r3.id(), PaymentMethod::Pix, Money::from_cents(30_000), "Entrada locação evento")?;
        Rentals::new(&mut *db, &clock).pick_up(r3.id())?;

        // Locação 4: reservada para daqui a 3 dias
        clock.set(at_day(now, 0, 10, 45));
        let r4 = Rentals::new(&mut *db, &clock).create(
            cli_escola.id(),
            at_day(now, 3, 8, 0),
            at_day(now, 4, 18, 0),
            Money::ZERO,
            vec![
                RentalLineInput { rental_item_id: loc_tenda.id(), quantity: 1, unit_price: Money::from_cents(18_000) },
                RentalLineInput { rental_item_id: loc_cadeira.id(), quantity: 40, unit_price: Money::from_cents(400) },
            ],
        )?;
        Rentals::new(&mut *db, &clock).register_payment(r4.id(), PaymentMethod::Pix, Money::from_cents(10_000), "Reserva confirmada")?;
        let _ = r4;

        // 7. Fluxo de Caixa (lançamentos manuais + transferência)
        let accounts = CashFlow::new(&mut *db, &clock).list_accounts(true)?;
        let caixa = accounts.iter().find(|a| a.data().name == "Caixa").map(|a| a.id()).unwrap_or(accounts[0].id());
        let banco = accounts.iter().find(|a| a.data().name == "Banco Principal").map(|a| a.id()).unwrap_or(accounts[0].id());

        let expense_cats = CashFlow::new(&mut *db, &clock).list_categories(Some(CashCategoryKind::Expense), true)?;
        let cat_aluguel = expense_cats.iter().find(|c| c.name() == "Aluguel").map(|c| c.id()).unwrap_or(expense_cats[0].id());
        let cat_fornecedores = expense_cats.iter().find(|c| c.name() == "Fornecedores").map(|c| c.id()).unwrap_or(expense_cats[0].id());
        let cat_energia = expense_cats.iter().find(|c| c.name() == "Energia e água").map(|c| c.id()).unwrap_or(expense_cats[0].id());

        let income_cats = CashFlow::new(&mut *db, &clock).list_categories(Some(CashCategoryKind::Income), true)?;
        let cat_outras_receitas = income_cats.iter().find(|c| c.name() == "Outras receitas").map(|c| c.id()).unwrap_or(income_cats[0].id());

        clock.set(at_day(now, -10, 17, 0));
        CashFlow::new(&mut *db, &clock).record_income(
            caixa,
            cat_outras_receitas,
            Money::from_cents(50_000),
            Some(at_day(now, -10, 8, 0)),
            "Fundo de troco inicial",
        )?;

        CashFlow::new(&mut *db, &clock).record_expense(
            banco,
            cat_aluguel,
            Money::from_cents(220_000),
            Some(at_day(now, -7, 10, 0)),
            "Aluguel do galpão",
        )?;

        CashFlow::new(&mut *db, &clock).record_expense(
            banco,
            cat_fornecedores,
            Money::from_cents(85_000),
            Some(at_day(now, -6, 15, 0)),
            "Reposição de descartáveis e cadeiras",
        )?;

        CashFlow::new(&mut *db, &clock).record_expense(
            banco,
            cat_energia,
            Money::from_cents(32_500),
            Some(at_day(now, -3, 11, 0)),
            "Conta de energia elétrica",
        )?;

        CashFlow::new(&mut *db, &clock).record_transfer(
            caixa,
            banco,
            Money::from_cents(25_000),
            Some(at_day(now, -1, 17, 30)),
            "Sangria do caixa para depósito bancário",
        )?;

        Ok(())
    })?;

    // Garante que o WAL seja consolidado no arquivo principal .db
    db.connection().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    drop(db);

    println!("Banco de teste populado com sucesso em: {}", config.db_path.display());
    println!("Usuários criados:");
    println!("  - admin    / admin123    (Administrador)");
    println!("  - gerente  / gerente123  (Gerente)");
    println!("  - operador / operador123 (Operador)");

    Ok(())
}
