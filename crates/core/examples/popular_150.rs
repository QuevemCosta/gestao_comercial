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

fn at_day(base: NaiveDateTime, days_offset: i64, hour: u32, minute: u32) -> NaiveDateTime {
    let date = base.date() + Duration::days(days_offset);
    let time = NaiveTime::from_hms_opt(hour, minute, 0).expect("horário válido");
    NaiveDateTime::new(date, time)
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

fn main() -> Result<(), Box<dyn Error>> {
    let mut db_path = PathBuf::from("target/debug/Dados/gestao_comercial.db");
    let mut reset = false;

    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--reset" => reset = true,
            path if !path.starts_with('-') => db_path = PathBuf::from(path),
            other => return Err(format!("opção desconhecida: {other}").into()),
        }
    }

    if db_path.exists() {
        if reset {
            remove_sqlite_files(&db_path)?;
        } else {
            return Err(format!(
                "O arquivo '{}' já existe. Passe --reset para recriá-lo.",
                db_path.display()
            )
            .into());
        }
    }

    let now = Local::now().naive_local();
    let clock = ScriptClock::new(at_day(now, -30, 8, 0));
    let mut db = Database::open(&db_path)?;

    let admin = auth_store::ensure_bootstrap_admin(
        db.connection_mut(),
        "admin",
        "Administrador",
        "admin123",
        clock.now(),
    )?
    .expect("admin inicial criado");

    auth_store::create_user(
        db.connection_mut(),
        "gerente",
        "Mariana Costa (Gerente)",
        "gerente123",
        Role::Manager,
        clock.now(),
    )?;

    auth_store::create_user(
        db.connection_mut(),
        "operador",
        "Lucas Ferreira (Operador)",
        "operador123",
        Role::Operator,
        clock.now(),
    )?;

    let mut counts = [0usize; 10];

    db.with_actor(Some(admin.id()), |db| -> Result<(), Box<dyn Error>> {
        // 1. Categorias (5)
        let cat_names = [
            "Mobiliário",
            "Descartáveis",
            "Bebidas e Gelo",
            "Artigos para Eventos",
            "Iluminação e Som",
        ];
        let mut categories = Vec::new();
        for name in cat_names {
            categories.push(Catalog::new(&mut *db, &clock).create_category(name)?);
        }
        counts[0] = categories.len();

        // 2. Produtos (20)
        let products_spec = [
            ("CAD-001", "Cadeira Plástica Branca", 0, 2_400, 4_500, 10, "un", 200),
            ("CAD-002", "Cadeira Bistrô Preta", 0, 3_200, 5_900, 8, "un", 150),
            ("MES-001", "Mesa Plástica Quadrada 70x70", 0, 4_800, 8_900, 5, "un", 120),
            ("MES-002", "Mesa Dobrável 1,80m", 0, 14_500, 26_900, 5, "un", 80),
            ("DSC-001", "Copo Descartável 200ml (100un)", 1, 380, 750, 20, "pct", 300),
            ("DSC-002", "Prato Descartável Raso (10un)", 1, 220, 490, 15, "pct", 250),
            ("DSC-003", "Guardanapo Folha Simples (50un)", 1, 190, 420, 15, "pct", 250),
            ("DSC-004", "Talher Descartável Reforçado (50un)", 1, 450, 950, 15, "pct", 200),
            ("BEB-001", "Gelo em Cubos 5kg", 2, 450, 1_100, 20, "sc", 200),
            ("BEB-002", "Água Mineral 500ml (Fardo 12un)", 2, 900, 1_800, 15, "fd", 180),
            ("BEB-003", "Refrigerante Lata 350ml (Fardo 12un)", 2, 2_400, 4_200, 10, "fd", 160),
            ("BEB-004", "Suco Integral 1L (Caixa 6un)", 2, 2_800, 4_900, 8, "cx", 120),
            ("EVT-001", "Toalha TNT Branca 2m x 1,4m", 3, 650, 1_490, 10, "un", 180),
            ("EVT-002", "Balão Látex N9 Sortido (50un)", 3, 790, 1_650, 10, "pct", 200),
            ("EVT-003", "Painel Decorativo Redondo 1,5m", 3, 8_500, 15_900, 3, "un", 60),
            ("EVT-004", "Suporte para Balões 7 Hastes", 3, 1_100, 2_290, 8, "un", 100),
            ("ILU-001", "Refletor LED RGB 50W", 4, 4_200, 7_900, 5, "un", 90),
            ("ILU-002", "Cordão de Luz Pisca 10m", 4, 1_800, 3_490, 8, "un", 120),
            ("SOM-001", "Caixa Amplificada 400W Bluetooth", 4, 38_000, 69_000, 2, "un", 40),
            ("SOM-002", "Microfone Sem Fio Duplo", 4, 15_000, 27_500, 3, "un", 50),
        ];

        let mut products = Vec::new();
        for (sku, name, cat_idx, buy, sell, min_stock, unit, initial_stock) in products_spec {
            let p = Catalog::new(&mut *db, &clock).create_product(ProductData {
                sku: sku.to_owned(),
                name: name.to_owned(),
                description: format!("{name} para uso comercial e eventos"),
                category_id: Some(categories[cat_idx].id()),
                purchase_price: Money::from_cents(buy),
                sale_price: Money::from_cents(sell),
                min_stock,
                unit: unit.to_owned(),
            })?;
            StockControl::new(&mut *db, &clock).register_entry(
                p.id(),
                initial_stock,
                "Estoque inicial",
            )?;
            products.push(p);
        }
        counts[1] = products.len();

        // 3. Clientes (25)
        let customer_names = [
            ("Ana Paula Lima", PersonType::Individual, Some("52998224725")),
            ("Carlos Eduardo Souza", PersonType::Individual, Some("11144477735")),
            ("Juliana Mendes Rocha", PersonType::Individual, None),
            ("Buffet Sabor & Festa Ltda", PersonType::Company, Some("11222333000181")),
            ("Colégio Horizonte S/A", PersonType::Company, Some("11444777000161")),
            ("Rafael Oliveira Santos", PersonType::Individual, None),
            ("Fernanda Costa Ribeiro", PersonType::Individual, None),
            ("Bruno Henrique Alves", PersonType::Individual, None),
            ("Patrícia Nogueira Dias", PersonType::Individual, None),
            ("Marcelo Teixeira Gomes", PersonType::Individual, None),
            ("Camila Ferreira Martins", PersonType::Individual, None),
            ("Rodrigo Nascimento Silva", PersonType::Individual, None),
            ("Larissa Cavalcante Moura", PersonType::Individual, None),
            ("Thiago Barbosa Correia", PersonType::Individual, None),
            ("Aline Monteiro Duarte", PersonType::Individual, None),
            ("Espaço Jardim Eventos Ltda", PersonType::Company, None),
            ("Casa de Festas Alegria ME", PersonType::Company, None),
            ("Igreja Batista Central", PersonType::Company, None),
            ("Associação Atlética Sul", PersonType::Company, None),
            ("Restaurante Sabor do Mar", PersonType::Company, None),
            ("Gabriel Vieira Cardoso", PersonType::Individual, None),
            ("Beatriz Azevedo Pinto", PersonType::Individual, None),
            ("Gustavo Rocha Moreira", PersonType::Individual, None),
            ("Vanessa Freitas Barros", PersonType::Individual, None),
            ("Eduardo Campos Araújo", PersonType::Individual, None),
        ];

        let mut customers = Vec::new();
        for (i, (name, ptype, doc)) in customer_names.iter().enumerate() {
            clock.set(at_day(now, -28 + (i as i64 % 5), 9, 0));
            let phone = format!("8599100{:04}", 1000 + i);
            let c = Customers::new(&mut *db, &clock).register(CustomerData {
                person_type: *ptype,
                name: (*name).to_owned(),
                document: doc.map(str::to_owned),
                phone: Some(phone.clone()),
                whatsapp: Some(phone),
                address: Some(Address::new(
                    &format!("Rua Principal, {}", 100 + i * 15),
                    "Aldeota",
                    "Fortaleza",
                )?),
                notes: String::new(),
            })?;
            customers.push(c);
        }
        counts[2] = customers.len();

        // 4. Entregadores (5)
        let deliverers_spec = [
            ("João Pedro Almeida", "85994443322", Some("52998224725"), "Fiorino branca"),
            ("Marcos Vinícius Dias", "85993332211", Some("11144477735"), "Moto baú"),
            ("Paulo Sérgio Tavares", "85992221100", None, "Van utilitária"),
            ("Diego Santana Lopes", "85991110099", None, "Saveiro cabine simples"),
            ("Henrique Matos Cunha", "85995554433", None, "Caminhão baú 3/4"),
        ];
        let mut deliverers = Vec::new();
        for (name, phone, doc, notes) in deliverers_spec {
            deliverers.push(Deliveries::new(&mut *db, &clock).register_deliverer(DelivererData {
                name: name.to_owned(),
                phone: phone.to_owned(),
                document: doc.map(str::to_owned),
                notes: notes.to_owned(),
            })?);
        }
        counts[3] = deliverers.len();

        // 5. Itens de Locação (10)
        let rental_items_spec = [
            ("Cadeira Plástica Branca (Locação)", "Mobiliário", 400, 300),
            ("Mesa Plástica Quadrada (Locação)", "Mobiliário", 1_500, 120),
            ("Mesa Redonda 1,20m MDF", "Mobiliário", 2_800, 60),
            ("Tenda Piramidal 3x3m Branca", "Estruturas", 18_000, 30),
            ("Tenda Piramidal 5x5m", "Estruturas", 32_000, 20),
            ("Caixa Térmica 100L", "Utensílios", 3_500, 50),
            ("Freezer Horizontal 300L", "Utensílios", 12_000, 20),
            ("Kit Som Básico (2 Caixas + Mesa)", "Áudio e Vídeo", 25_000, 15),
            ("Jogo de Luzes LED Festa", "Iluminação", 8_500, 25),
            ("Pula-Pula Inflável 3x3m", "Recreação", 22_000, 15),
        ];
        let mut rental_items = Vec::new();
        for (name, cat, price, qty) in rental_items_spec {
            rental_items.push(Rentals::new(&mut *db, &clock).register_item(
                RentalItemData {
                    name: name.to_owned(),
                    description: format!("{name} higienizado"),
                    category: cat.to_owned(),
                    rental_price: Money::from_cents(price),
                    notes: String::new(),
                },
                qty,
            )?);
        }
        counts[4] = rental_items.len();

        // 6. Pedidos (25), Vendas (20) e Entregas (10)
        let origins = [OrderOrigin::Whatsapp, OrderOrigin::InPerson, OrderOrigin::Other];
        let methods = [
            PaymentMethod::Pix,
            PaymentMethod::Cash,
            PaymentMethod::CreditCard,
            PaymentMethod::DebitCard,
        ];

        for i in 0..25 {
            let day_offset = -24 + (i as i64);
            clock.set(at_day(now, day_offset, 9 + (i as u32 % 5), (i as u32 * 7) % 60));
            let customer = &customers[i % customers.len()];
            let is_delivery = i < 10;
            let mode = if is_delivery { ReceiveMode::Delivery } else { ReceiveMode::Pickup };
            let order = Orders::new(&mut *db, &clock).create(
                customer.id(),
                origins[i % origins.len()],
                mode,
                None,
            )?;
            let p1 = &products[i % products.len()];
            let p2 = &products[(i + 3) % products.len()];
            Orders::new(&mut *db, &clock).set_items(
                order.id(),
                vec![
                    OrderItemInput {
                        product_id: p1.id(),
                        quantity: 2 + (i as i64 % 4),
                        unit_price: p1.data().sale_price,
                        discount: Money::ZERO,
                    },
                    OrderItemInput {
                        product_id: p2.id(),
                        quantity: 1 + (i as i64 % 3),
                        unit_price: p2.data().sale_price,
                        discount: Money::ZERO,
                    },
                ],
            )?;
            counts[5] += 1;

            if i < 20 {
                let sale = Sales::new(&mut *db, &clock).confirm_order(order.id())?;
                counts[6] += 1;
                let total = sale.total()?;
                if i == 18 || i == 19 {
                    Sales::new(&mut *db, &clock).cancel(sale.id(), "Cancelado a pedido do cliente")?;
                } else if i % 4 == 0 {
                    // Pagamento parcial
                    let partial = Money::from_cents(total.cents() / 2);
                    Sales::new(&mut *db, &clock).register_payment(
                        sale.id(),
                        methods[i % methods.len()],
                        partial,
                        "Entrada 50%",
                    )?;
                } else if i % 5 != 0 {
                    // Pago integralmente e concluído
                    Sales::new(&mut *db, &clock).register_payment(
                        sale.id(),
                        methods[i % methods.len()],
                        total,
                        "Pagamento integral",
                    )?;
                    Sales::new(&mut *db, &clock).complete(sale.id())?;
                }

                if is_delivery {
                    let del = Deliveries::new(&mut *db, &clock).create_for_order(
                        order.id(),
                        NewDeliveryInput {
                            contact_phone: customer.data().phone.clone().unwrap_or_else(|| "85999990000".to_owned()),
                            fee: Money::from_cents(1_500 + (i as i64 * 200)),
                            notes: format!("Entrega pedido #{}", i + 1),
                            scheduled_for: Some(at_day(now, day_offset, 15, 0)),
                        },
                    )?;
                    counts[7] += 1;
                    let deliv = &deliverers[i % deliverers.len()];
                    Deliveries::new(&mut *db, &clock).assign(del.id(), deliv.id())?;
                    if i < 6 {
                        clock.set(at_day(now, day_offset, 15, 10));
                        Deliveries::new(&mut *db, &clock).depart(del.id())?;
                        clock.set(at_day(now, day_offset, 15, 45));
                        Deliveries::new(&mut *db, &clock).complete(del.id(), "Recebedor local", "Entregue")?;
                    } else if i == 6 {
                        clock.set(at_day(now, day_offset, 15, 15));
                        Deliveries::new(&mut *db, &clock).depart(del.id())?;
                        clock.set(at_day(now, day_offset, 16, 0));
                        Deliveries::new(&mut *db, &clock).fail(del.id(), "Destinatário ausente")?;
                    } else if i == 7 {
                        clock.set(at_day(now, day_offset, 15, 20));
                        Deliveries::new(&mut *db, &clock).depart(del.id())?;
                    }
                }
            }
        }

        // 7. Locações (15)
        for i in 0..15 {
            let start_offset = -20 + (i as i64 * 2);
            clock.set(at_day(now, start_offset.min(0), 10, 0));
            let customer = &customers[(i * 2) % customers.len()];
            let item1 = &rental_items[i % rental_items.len()];
            let item2 = &rental_items[(i + 1) % rental_items.len()];
            let rental = Rentals::new(&mut *db, &clock).create(
                customer.id(),
                at_day(now, start_offset, 9, 0),
                at_day(now, start_offset + 1, 18, 0),
                Money::ZERO,
                vec![
                    RentalLineInput {
                        rental_item_id: item1.id(),
                        quantity: 2,
                        unit_price: item1.data().rental_price,
                    },
                    RentalLineInput {
                        rental_item_id: item2.id(),
                        quantity: 1,
                        unit_price: item2.data().rental_price,
                    },
                ],
            )?;
            counts[8] += 1;

            let total = rental.total()?;
            Rentals::new(&mut *db, &clock).register_payment(
                rental.id(),
                methods[i % methods.len()],
                if i % 3 == 0 { Money::from_cents(total.cents() / 2) } else { total },
                "Pagamento locação",
            )?;

            if start_offset < -2 {
                clock.set(at_day(now, start_offset, 9, 30));
                Rentals::new(&mut *db, &clock).pick_up(rental.id())?;
                clock.set(at_day(now, start_offset + 1, 17, 30));
                let returns: Vec<ReturnLineInput> = rental
                    .lines()
                    .iter()
                    .map(|l| ReturnLineInput {
                        line_id: l.id(),
                        returned: l.quantity(),
                        damaged: 0,
                        lost: 0,
                        notes: "Devolvido OK".to_owned(),
                    })
                    .collect();
                Rentals::new(&mut *db, &clock).register_return(rental.id(), returns)?;
            } else if start_offset <= 0 {
                clock.set(at_day(now, start_offset, 9, 30));
                Rentals::new(&mut *db, &clock).pick_up(rental.id())?;
            }
        }

        // 8. Lançamentos manuais no Fluxo de Caixa (15)
        let accounts = CashFlow::new(&mut *db, &clock).list_accounts(true)?;
        let caixa = accounts.iter().find(|a| a.data().name == "Caixa").map(|a| a.id()).unwrap_or(accounts[0].id());
        let banco = accounts.iter().find(|a| a.data().name == "Banco Principal").map(|a| a.id()).unwrap_or(accounts[0].id());

        let expense_cats = CashFlow::new(&mut *db, &clock).list_categories(Some(CashCategoryKind::Expense), true)?;
        let cat_exp = expense_cats[0].id();
        let income_cats = CashFlow::new(&mut *db, &clock).list_categories(Some(CashCategoryKind::Income), true)?;
        let cat_inc = income_cats[0].id();

        for i in 0..15 {
            let day_offset = -15 + (i as i64);
            clock.set(at_day(now, day_offset, 17, 0));
            if i % 3 == 0 {
                CashFlow::new(&mut *db, &clock).record_income(
                    caixa,
                    cat_inc,
                    Money::from_cents(15_000 + (i as i64 * 2_500)),
                    Some(at_day(now, day_offset, 16, 0)),
                    &format!("Receita operacional avulsa #{}", i + 1),
                )?;
            } else {
                CashFlow::new(&mut *db, &clock).record_expense(
                    if i % 2 == 0 { banco } else { caixa },
                    expense_cats[i % expense_cats.len()].id(),
                    Money::from_cents(8_000 + (i as i64 * 3_500)),
                    Some(at_day(now, day_offset, 16, 30)),
                    &format!("Despesa operacional #{} ({})", i + 1, if i % 2 == 0 { "Banco" } else { "Caixa" }),
                )?;
            }
            let _ = cat_exp;
            counts[9] += 1;
        }

        Ok(())
    })?;

    db.connection().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    drop(db);

    let total: usize = counts.iter().sum();
    println!("Banco populado em: {}", db_path.display());
    println!("Categorias: {}", counts[0]);
    println!("Produtos: {}", counts[1]);
    println!("Clientes: {}", counts[2]);
    println!("Entregadores: {}", counts[3]);
    println!("Itens de locação: {}", counts[4]);
    println!("Pedidos: {}", counts[5]);
    println!("Vendas: {}", counts[6]);
    println!("Entregas: {}", counts[7]);
    println!("Locações: {}", counts[8]);
    println!("Lançamentos manuais de caixa: {}", counts[9]);
    println!("TOTAL DE REGISTROS: {total}");

    Ok(())
}
