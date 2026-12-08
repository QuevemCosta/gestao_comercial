use std::error::Error;

use gestao_comercial::infrastructure::database::Database;
use gestao_comercial::presentation::controller::logistics::{
    DelivererForm, DraftLine, NewDeliveryForm, RentalForm, RentalItemForm,
};
use gestao_comercial::presentation::controller::{
    Controller, CustomerForm, ItemForm, OrderForm, ProductForm, StockAction,
};

type TestResult = Result<(), Box<dyn Error>>;

fn controller() -> Result<Controller, Box<dyn Error>> {
    Ok(Controller::new(Database::open_in_memory()?))
}

fn product_form(sku: &str, sale: &str) -> ProductForm {
    ProductForm {
        sku: sku.to_owned(),
        name: "Cadeira plástica".to_owned(),
        purchase: "10,00".to_owned(),
        sale: sale.to_owned(),
        min_stock: "2".to_owned(),
        unit: "un".to_owned(),
        ..ProductForm::default()
    }
}

#[test]
fn saved_product_appears_formatted_in_the_list() -> TestResult {
    let mut c = controller()?;
    c.save_product(product_form("cad-01", "25,50"))?;

    let rows = c.product_rows("")?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sku.as_str(), "CAD-01");
    assert_eq!(rows[0].sale_price.as_str(), "R$ 25,50");
    assert_eq!(rows[0].status.as_str(), "Sem estoque");
    Ok(())
}

#[test]
fn invalid_price_is_reported_and_nothing_is_saved() -> TestResult {
    let mut c = controller()?;
    let err = c.save_product(product_form("cad-02", "abc")).unwrap_err();
    assert!(err.contains("preço de venda"));
    assert!(c.product_rows("")?.is_empty());
    Ok(())
}

#[test]
fn product_can_be_linked_to_a_category() -> TestResult {
    let mut c = controller()?;
    c.save_category("", "Mobiliário")?;
    c.load_categories()?;
    assert_eq!(c.category_options().len(), 2);

    let mut form = product_form("mes-01", "100,00");
    form.category_index = 1;
    c.save_product(form)?;

    let rows = c.product_rows("")?;
    assert_eq!(rows[0].category.as_str(), "Mobiliário");
    Ok(())
}

#[test]
fn stock_movements_follow_operations_and_block_overdraw() -> TestResult {
    let mut c = controller()?;
    c.save_product(product_form("cad-03", "25,00"))?;
    let id = c.product_rows("")?[0].id.to_string();

    c.stock_operation(&id, StockAction::Entry, "5", "compra")?;
    let (label, movements) = c.select_stock_item(&id)?;
    assert!(label.contains("CAD-03"));
    assert_eq!(movements.len(), 1);
    assert_eq!(movements[0].delta.as_str(), "+5");

    let err = c
        .stock_operation(&id, StockAction::Exit, "9", "venda")
        .unwrap_err();
    assert!(err.contains("estoque insuficiente"));
    Ok(())
}

#[test]
fn customer_form_validates_document_and_address() -> TestResult {
    let mut c = controller()?;
    let base = CustomerForm {
        name: "Ana Paula Lima".to_owned(),
        phone: "(85) 99999-8888".to_owned(),
        ..CustomerForm::default()
    };

    let bad_document = CustomerForm {
        document: "12345678901".to_owned(),
        ..base.clone()
    };
    assert!(c.save_customer(bad_document).unwrap_err().contains("CPF"));

    let partial_address = CustomerForm {
        street: "Rua A, 1".to_owned(),
        ..base.clone()
    };
    assert!(c
        .save_customer(partial_address)
        .unwrap_err()
        .contains("logradouro"));

    c.save_customer(CustomerForm {
        document: "529.982.247-25".to_owned(),
        ..base
    })?;
    assert_eq!(c.customer_rows("ana")?.len(), 1);
    Ok(())
}

#[test]
fn dashboard_exposes_all_indicator_cards() -> TestResult {
    let mut c = controller()?;
    let cards = c.dashboard()?;
    assert_eq!(cards.len(), 15);
    assert_eq!(cards[0].label.as_str(), "Vendas do dia");
    assert_eq!(cards[0].value.as_str(), "0");
    assert_eq!(cards[9].label.as_str(), "Itens disponíveis para locação agora");
    assert_eq!(cards[9].value.as_str(), "0");
    assert_eq!(cards[10].label.as_str(), "Recebido em locações (total)");
    assert_eq!(cards[10].value.as_str(), "R$ 0,00");
    assert_eq!(cards[11].label.as_str(), "A receber de locações (total)");
    assert_eq!(cards[11].value.as_str(), "R$ 0,00");
    assert_eq!(cards[12].label.as_str(), "Entregas do dia");
    assert_eq!(cards[14].label.as_str(), "Entregas aguardando entregador");
    Ok(())
}

#[test]
fn product_stock_is_reported_even_for_inactive_products() -> TestResult {
    let mut c = controller()?;
    c.save_product(product_form("cad-04", "25,00"))?;
    let id = c.product_rows("")?[0].id.to_string();

    c.stock_operation(&id, StockAction::Entry, "7", "carga inicial")?;
    c.toggle_product(&id)?;

    assert_eq!(c.product_stock(&id)?, "7");
    Ok(())
}


#[test]
fn new_product_can_register_initial_stock_movement() -> TestResult {
    let mut c = controller()?;

    let mut invalid = product_form("cad-neg", "25,00");
    invalid.initial_stock = "-3".to_owned();
    let err = c.save_product(invalid).unwrap_err();
    assert!(err.contains("negativo"));
    assert!(c.product_rows("")?.is_empty());

    let mut form = product_form("cad-ini", "25,00");
    form.initial_stock = "12".to_owned();
    let msg = c.save_product(form)?;
    assert!(msg.contains("12"));

    let id = c.product_rows("")?[0].id.to_string();
    assert_eq!(c.product_stock_value(&id)?, 12);
    let (_, movements) = c.select_stock_item(&id)?;
    assert_eq!(movements.len(), 1);
    assert_eq!(movements[0].delta.as_str(), "+12");
    Ok(())
}

#[test]
fn order_confirmation_opens_sale_with_contextual_next_step_flags() -> TestResult {
    let mut c = controller()?;
    c.save_customer(CustomerForm {
        name: "Ana Paula Lima".to_owned(),
        phone: "(85) 99999-8888".to_owned(),
        street: "Rua das Flores, 120".to_owned(),
        neighborhood: "Centro".to_owned(),
        city: "Fortaleza".to_owned(),
        ..CustomerForm::default()
    })?;
    let mut prod = product_form("cad-05", "40,00");
    prod.initial_stock = "10".to_owned();
    c.save_product(prod)?;
    c.load_lookups()?;

    let order_id = c.save_order(OrderForm {
        customer_index: 0,
        origin_index: 0,
        mode_index: 0, // entrega
        street: "Rua das Flores, 120".to_owned(),
        neighborhood: "Centro".to_owned(),
        city: "Fortaleza".to_owned(),
        ..OrderForm::default()
    })?;
    c.add_order_item(
        &order_id,
        ItemForm {
            product_index: 0,
            quantity: "2".to_owned(),
            unit_price: String::new(),
            discount: "0,00".to_owned(),
        },
    )?;

    let (sale_id, message) = c.confirm_order_to_sale(&order_id)?;
    assert!(message.contains("Pedido confirmado"));

    let view = c.load_sale(&sale_id)?;
    assert!(view.can_complete);
    assert!(view.can_cancel);
    assert!(view.can_pay);
    assert!(view.can_schedule_delivery);
    assert!(view.existing_delivery_id.is_empty());

    // Índice do pedido para atalho "Agendar entrega"
    let order_idx = c.delivery_order_index_for_sale(&sale_id)?;
    assert_eq!(order_idx, 0);

    let (delivery_id, _) = c.create_delivery_and_open(NewDeliveryForm {
        order_index: order_idx,
        phone: String::new(),
        fee: "10,00".to_owned(),
        notes: String::new(),
        scheduled: String::new(),
    })?;

    // Após criar entrega, o botão troca para "Abrir entrega"
    let view = c.load_sale(&sale_id)?;
    assert!(!view.can_schedule_delivery);
    assert_eq!(view.existing_delivery_id, delivery_id);

    // Após quitar o pagamento, can_pay e has_balance viram false
    c.register_payment(&sale_id, 1, "80,00", "PIX total")?;
    let pay_view = c.load_payment_view(&sale_id)?;
    assert!(!pay_view.has_balance);
    assert!(!c.load_sale(&sale_id)?.can_pay);

    // Após concluir a venda, can_complete e can_cancel viram false
    c.complete_sale(&sale_id)?;
    let final_view = c.load_sale(&sale_id)?;
    assert!(!final_view.can_complete);
    assert!(!final_view.can_cancel);
    Ok(())
}

#[test]
fn rental_view_and_payments_screen_expose_contextual_flags_and_balances() -> TestResult {
    let mut c = controller()?;
    c.save_customer(CustomerForm {
        name: "Carlos Souza".to_owned(),
        phone: "(85) 98888-7777".to_owned(),
        ..CustomerForm::default()
    })?;
    c.save_rental_item(RentalItemForm {
        name: "Mesa redonda".to_owned(),
        category: "Mobiliário".to_owned(),
        price: "25,00".to_owned(),
        initial_total: "5".to_owned(),
        ..RentalItemForm::default()
    })?;
    c.load_lookups()?;

    let row = c.rental_draft_line(0, "2", "")?;
    let lines = vec![DraftLine {
        item_id: row.item_id.to_string(),
        quantity: row.quantity.to_string(),
        price: row.price.to_string(),
    }];
    c.create_rental(
        RentalForm {
            customer_index: 0,
            pickup: "10/01/2099 08:00".to_owned(),
            expected: "10/01/2099 18:00".to_owned(),
            discount: "0,00".to_owned(),
        },
        &lines,
    )?;

    let rental_id = c.rental_rows()?[0].id.to_string();

    // Reservada: pode retirar, pagar e cancelar; ainda não pode devolver
    let reserved = c.load_rental(&rental_id)?;
    assert!(reserved.can_pickup);
    assert!(!reserved.can_return);
    assert!(reserved.can_pay);
    assert!(reserved.can_cancel);
    assert!(!reserved.is_closed);
    assert_eq!(reserved.remaining_amount, "50,00");

    // Aparece na aba Locações da tela Pagamentos
    let balances = c.rental_balance_rows()?;
    assert_eq!(balances.len(), 1);
    let pay_view = c.load_rental_payment_view(&rental_id)?;
    assert!(pay_view.has_balance);
    assert_eq!(pay_view.remaining_amount, "50,00");

    // Retirada: não pode mais retirar nem cancelar; agora pode devolver
    c.rental_pick_up(&rental_id)?;
    let active = c.load_rental(&rental_id)?;
    assert!(!active.can_pickup);
    assert!(active.can_return);
    assert!(!active.can_cancel);

    // Paga tudo: some de rental_balance_rows e registra no histórico de RentalView
    c.rental_pay(&rental_id, 1, "50,00", "PIX")?;
    assert!(c.rental_balance_rows()?.is_empty());
    let paid = c.load_rental(&rental_id)?;
    assert!(!paid.can_pay);
    assert_eq!(paid.payments.len(), 1);

    // Devolve tudo: fecha a locação
    c.rental_register_return(&rental_id, 0, "2", "0", "0", "")?;
    let closed = c.load_rental(&rental_id)?;
    assert!(closed.is_closed);
    assert!(!closed.can_return);
    Ok(())
}

#[test]
fn delivery_view_exposes_exact_state_transition_flags() -> TestResult {
    let mut c = controller()?;
    c.save_customer(CustomerForm {
        name: "Ana Paula Lima".to_owned(),
        phone: "(85) 99999-8888".to_owned(),
        street: "Rua A, 10".to_owned(),
        neighborhood: "Centro".to_owned(),
        city: "Fortaleza".to_owned(),
        ..CustomerForm::default()
    })?;
    let mut prod = product_form("cad-06", "30,00");
    prod.initial_stock = "5".to_owned();
    c.save_product(prod)?;
    c.save_deliverer(DelivererForm {
        name: "João Moto".to_owned(),
        phone: "(85) 97777-6666".to_owned(),
        ..DelivererForm::default()
    })?;
    c.load_lookups()?;

    let order_id = c.save_order(OrderForm {
        customer_index: 0,
        origin_index: 0,
        mode_index: 0,
        street: "Rua A, 10".to_owned(),
        neighborhood: "Centro".to_owned(),
        city: "Fortaleza".to_owned(),
        ..OrderForm::default()
    })?;
    c.add_order_item(
        &order_id,
        ItemForm {
            product_index: 0,
            quantity: "1".to_owned(),
            unit_price: String::new(),
            discount: "0,00".to_owned(),
        },
    )?;
    c.confirm_order(&order_id)?;

    let (delivery_id, _) = c.create_delivery_and_open(NewDeliveryForm {
        order_index: 0,
        phone: String::new(),
        fee: "5,00".to_owned(),
        notes: String::new(),
        scheduled: String::new(),
    })?;

    // Aguardando agendamento
    let v1 = c.load_delivery(&delivery_id)?;
    assert!(v1.can_schedule);
    assert!(v1.can_assign);
    assert!(!v1.can_depart);
    assert!(!v1.needs_deliverer_to_depart);
    assert!(!v1.can_complete);
    assert!(!v1.can_fail);
    assert!(v1.can_cancel);
    assert!(!v1.is_closed);

    // Agendada sem entregador
    c.schedule_delivery(&delivery_id, "10/01/2099 10:00")?;
    let v2 = c.load_delivery(&delivery_id)?;
    assert!(v2.needs_deliverer_to_depart);
    assert!(!v2.can_depart);

    // Entregador atribuído -> libera saída
    c.assign_delivery(&delivery_id, 0)?;
    let v3 = c.load_delivery(&delivery_id)?;
    assert!(!v3.needs_deliverer_to_depart);
    assert!(v3.can_depart);

    // Em rota -> libera entregue e não entregue; não pode reagendar nem cancelar
    c.depart_delivery(&delivery_id)?;
    let v4 = c.load_delivery(&delivery_id)?;
    assert!(!v4.can_schedule);
    assert!(!v4.can_depart);
    assert!(v4.can_complete);
    assert!(v4.can_fail);
    assert!(!v4.can_cancel);

    // Entregue -> terminal
    c.complete_delivery(&delivery_id, "Ana", "OK")?;
    let v5 = c.load_delivery(&delivery_id)?;
    assert!(v5.is_closed);
    assert!(!v5.can_schedule);
    assert!(!v5.can_assign);
    assert!(!v5.can_depart);
    assert!(!v5.can_complete);
    assert!(!v5.can_fail);
    assert!(!v5.can_cancel);
    Ok(())
}


#[test]
fn search_and_status_filters_work_across_stock_orders_sales_and_rentals() -> TestResult {
    let mut c = controller()?;
    c.save_customer(CustomerForm {
        name: "José Álvares".to_owned(),
        phone: "(85) 99999-1111".to_owned(),
        ..CustomerForm::default()
    })?;
    c.save_customer(CustomerForm {
        name: "Maria Silva".to_owned(),
        phone: "(85) 99999-2222".to_owned(),
        ..CustomerForm::default()
    })?;

    let mut p_ok = product_form("CAD-10", "30,00");
    p_ok.name = "Cadeira Reforçada".to_owned();
    p_ok.initial_stock = "10".to_owned();
    c.save_product(p_ok)?;

    let mut p_low = product_form("MES-10", "80,00");
    p_low.name = "Mesa Dobrável".to_owned();
    p_low.initial_stock = "1".to_owned(); // min_stock = 2 -> estoque baixo
    c.save_product(p_low)?;
    c.load_lookups()?;

    // Estoque: busca parcial e filtro de estoque baixo
    assert_eq!(c.stock_items_filtered("mesa", false)?.len(), 1);
    let low_only = c.stock_items_filtered("", true)?;
    assert_eq!(low_only.len(), 1);
    assert_eq!(low_only[0].sku.as_str(), "MES-10");

    // Pedidos: 1 rascunho (Maria) e 1 confirmado -> venda (José)
    let order_jose = c.save_order(OrderForm {
        customer_index: 0, // José Álvares
        origin_index: 1,
        mode_index: 1, // retirada
        ..OrderForm::default()
    })?;
    c.add_order_item(
        &order_jose,
        ItemForm {
            product_index: 0,
            quantity: "1".to_owned(),
            unit_price: String::new(),
            discount: "0,00".to_owned(),
        },
    )?;
    let (sale_id, _) = c.confirm_order_to_sale(&order_jose)?;

    let _order_maria = c.save_order(OrderForm {
        customer_index: 1, // Maria Silva
        origin_index: 0,
        mode_index: 1,
        ..OrderForm::default()
    })?;

    assert_eq!(c.order_rows_filtered("jose", 0)?.len(), 1);
    assert_eq!(c.order_rows_filtered("", 1)?.len(), 1); // Em elaboração
    assert_eq!(c.order_rows_filtered("", 2)?.len(), 1); // Confirmados

    // Vendas: busca parcial sem acento pelo nome do cliente + filtro "Com saldo a receber"
    assert_eq!(c.sale_rows_filtered("alvares", 0)?.len(), 1);
    assert_eq!(c.sale_rows_filtered("", 1)?.len(), 1); // Com saldo
    c.register_payment(&sale_id, 0, "30,00", "Dinheiro")?;
    assert!(c.sale_rows_filtered("", 1)?.is_empty());

    // Locações: busca parcial por cliente + filtro por status
    c.save_rental_item(RentalItemForm {
        name: "Toalha Branca".to_owned(),
        category: "Tecidos".to_owned(),
        price: "10,00".to_owned(),
        initial_total: "10".to_owned(),
        ..RentalItemForm::default()
    })?;
    let row = c.rental_draft_line(0, "2", "")?;
    c.create_rental(
        RentalForm {
            customer_index: 1, // Maria
            pickup: "10/01/2099 08:00".to_owned(),
            expected: "10/01/2099 18:00".to_owned(),
            discount: "0,00".to_owned(),
        },
        &[DraftLine {
            item_id: row.item_id.to_string(),
            quantity: row.quantity.to_string(),
            price: row.price.to_string(),
        }],
    )?;
    assert_eq!(c.rental_rows_filtered("maria", 3)?.len(), 1); // Reservadas
    assert!(c.rental_rows_filtered("jose", 0)?.is_empty());
    Ok(())
}

#[test]
fn rental_return_all_good_closes_multi_line_rental_in_one_action() -> TestResult {
    let mut c = controller()?;
    c.save_customer(CustomerForm {
        name: "Beatriz Costa".to_owned(),
        phone: "(85) 98888-3333".to_owned(),
        ..CustomerForm::default()
    })?;
    c.save_rental_item(RentalItemForm {
        name: "Cadeira".to_owned(),
        category: "Mobiliário".to_owned(),
        price: "5,00".to_owned(),
        initial_total: "20".to_owned(),
        ..RentalItemForm::default()
    })?;
    c.save_rental_item(RentalItemForm {
        name: "Mesa".to_owned(),
        category: "Mobiliário".to_owned(),
        price: "15,00".to_owned(),
        initial_total: "5".to_owned(),
        ..RentalItemForm::default()
    })?;
    c.load_lookups()?;

    let r1 = c.rental_draft_line(0, "4", "")?;
    let r2 = c.rental_draft_line(1, "2", "")?;
    let lines = vec![
        DraftLine {
            item_id: r1.item_id.to_string(),
            quantity: r1.quantity.to_string(),
            price: r1.price.to_string(),
        },
        DraftLine {
            item_id: r2.item_id.to_string(),
            quantity: r2.quantity.to_string(),
            price: r2.price.to_string(),
        },
    ];
    c.create_rental(
        RentalForm {
            customer_index: 0,
            pickup: "10/01/2099 08:00".to_owned(),
            expected: "10/01/2099 18:00".to_owned(),
            discount: "0,00".to_owned(),
        },
        &lines,
    )?;

    let rental_id = c.rental_rows()?[0].id.to_string();
    c.rental_pick_up(&rental_id)?;

    let msg = c.rental_return_all_good(&rental_id)?;
    assert!(msg.contains("encerrada"));

    let closed = c.load_rental(&rental_id)?;
    assert!(closed.is_closed);
    assert!(!closed.can_return);
    assert!(closed.lines.iter().all(|line| line.outstanding.as_str() == "0"));
    Ok(())
}

#[test]
fn date_and_period_presets_produce_valid_parseable_ranges() -> TestResult {
    let mut c = controller()?;

    for preset in ["today", "7days", "this-month", "last-month"] {
        let (from, to) = c.period_preset(preset);
        assert!(!from.is_empty());
        assert!(!to.is_empty());
        // Deve ser aceito diretamente por report_table e cash_flow_dashboard
        c.report_table(0, &from, &to)?;
        c.cash_flow_dashboard(&from, &to, 0)?;
    }
    assert_eq!(c.period_preset("all"), (String::new(), String::new()));

    for preset in ["today", "tomorrow", "24h"] {
        let (pickup, expected) = c.rental_period_preset(preset);
        let p = gestao_comercial::presentation::controller::logistics::parse_datetime(
            "retirada", &pickup,
        )?;
        let e = gestao_comercial::presentation::controller::logistics::parse_datetime(
            "devolução",
            &expected,
        )?;
        assert!(e > p);
    }

    for preset in ["in-1h", "today-18", "tomorrow-09"] {
        let dt = c.delivery_datetime_preset(preset);
        gestao_comercial::presentation::controller::logistics::parse_datetime("agendamento", &dt)?;
    }

    assert!(!c.delivery_day_preset("today").is_empty());
    assert!(!c.delivery_day_preset("tomorrow").is_empty());
    Ok(())
}


#[test]
fn dashboard_overview_aggregates_kpis_charts_filters_and_alerts() -> TestResult {
    let mut c = controller()?;

    // Produto sem estoque entra nos alertas e em produtos críticos
    c.save_product(product_form("SKU-ZERO", "100,00"))?;
    // Produto com estoque e venda parcial para gerar faturamento, recebido e a receber
    let mut stocked = product_form("SKU-OK", "200,00");
    stocked.initial_stock = "5".to_owned();
    c.save_product(stocked)?;
    c.save_customer(CustomerForm {
        name: "Cliente Painel".to_owned(),
        phone: "(85) 99999-1111".to_owned(),
        ..CustomerForm::default()
    })?;
    c.load_lookups()?;

    let order_id = c.save_order(OrderForm {
        customer_index: 0,
        origin_index: 0,
        mode_index: 1, // Retirada
        ..OrderForm::default()
    })?;
    let prod_idx = c
        .product_rows("")?
        .iter()
        .position(|p| p.sku.as_str() == "SKU-OK")
        .unwrap() as i32;
    c.add_order_item(
        &order_id,
        ItemForm {
            product_index: prod_idx,
            quantity: "2".to_owned(),
            unit_price: String::new(),
            discount: "0,00".to_owned(),
        },
    )?;
    c.confirm_order(&order_id)?;
    let sale_id = c.sale_rows("")?[0].id.to_string();
    c.register_payment(&sale_id, 1, "150,00", "PIX")?;

    // Escopo "Ver todas" (0), Período "Hoje" (0), gráficos "Hoje" (0)
    let ov = c.dashboard_overview(0, 0, 0, 0)?;
    assert_eq!(ov.sold_label, "Vendido hoje");
    assert_eq!(ov.sold_value, "R$ 400,00");
    assert_eq!(ov.sold_badge, "+1 pedido");
    assert_eq!(ov.received_value, "R$ 150,00");
    assert_eq!(ov.receivable_value, "R$ 250,00");
    assert_eq!(ov.receivable_subtitle, "1 título");
    assert_eq!(ov.alerts.len(), 4);
    assert_eq!(ov.alerts[2].title.as_str(), "Produtos sem estoque");
    assert_eq!(ov.alerts[2].count.as_str(), "01");
    assert_eq!(ov.total_alerts_count, 1);
    assert_eq!(ov.sales_chart.points.len(), 6);
    assert!(!ov.sales_chart.line_path.is_empty());
    assert!(!ov.sales_chart.area_path.is_empty());
    assert_eq!(ov.rentals_chart.points.len(), 6);

    // Filtro de período "Semana" (1) e "Mês" (2)
    let ov_week = c.dashboard_overview(1, 1, 1, 1)?;
    assert_eq!(ov_week.sold_label, "Vendido (7 dias)");
    assert_eq!(ov_week.sales_chart.title, "Vendas na semana");
    assert_eq!(ov_week.sales_chart.points.len(), 7);
    assert_eq!(ov_week.rentals_chart.title, "Locações na semana");
    assert_eq!(ov_week.rentals_chart.points.len(), 7);

    let ov_month = c.dashboard_overview(2, 2, 2, 2)?;
    assert_eq!(ov_month.sold_label, "Locado no mês");
    assert_eq!(ov_month.sold_value, "R$ 0,00");
    assert_eq!(ov_month.sales_chart.title, "Vendas no mês");
    assert_eq!(ov_month.rentals_chart.title, "Locações no mês");

    Ok(())
}
