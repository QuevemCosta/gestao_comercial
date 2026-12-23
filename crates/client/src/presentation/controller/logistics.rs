//! Telas de locações, entregas e entregadores. Estende o `Controller` com as
//! ações e consultas dessas áreas, sempre por meio dos casos de uso.

use std::collections::HashSet;
use std::path::PathBuf;

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime};
use slint::SharedString;
use uuid::Uuid;

use crate::application::clock::Clock;
use crate::application::deliveries::{Deliveries, NewDeliveryInput};
use crate::application::issuer::IssuerService;
use crate::application::orders::Orders;
use crate::application::rentals::{Rentals, RentalLineInput, ReturnLineInput};
use crate::application::sales::Sales;
use crate::domain::deliverer::{Deliverer, DelivererData};
use crate::domain::delivery::DeliveryStatus;
use crate::domain::order::{Order, OrderStatus, ReceiveMode};
use crate::domain::rental::RentalStatus;
use crate::domain::rental_item::{RentalItem, RentalItemData};
use crate::domain::repositories::{DeliveryFilter, OrderFilter, RentalFilter, SaleFilter};
use crate::domain::sale::SaleStatus;
use crate::domain::text::search_key;
use crate::domain::value_objects::Money;
use crate::presentation::format::{parse_int, parse_money, plain_money};
use crate::presentation::receipt::IssuerPrintInfo;
use crate::presentation::rental_term::{self, RentalTermData, RentalTermItem};
use crate::presentation::{
    BalanceRow, CalendarDay, DashCard, DelivererRow, DeliveryRow, DraftLineRow, PaymentRow,
    RentalItemRow, RentalLineRow, RentalRow,
};

use super::{
    card, msg, non_empty, parse_id, payment_label, payment_method_from_index, payment_row,
    Controller, PaymentView,
};

// ---------- Formulários e visões ----------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RentalItemForm {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub price: String,
    pub notes: String,
    /// Usado somente no cadastro; em edição é ignorado.
    pub initial_total: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RentalForm {
    /// Índice entre os clientes ativos; -1 significa "nenhum".
    pub customer_index: i32,
    pub pickup: String,
    pub expected: String,
    pub discount: String,
}

/// Linha do rascunho de locação, mantida pela própria tela.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DraftLine {
    pub item_id: String,
    pub quantity: String,
    pub price: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DelivererForm {
    pub id: String,
    pub name: String,
    pub phone: String,
    pub document: String,
    pub notes: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewDeliveryForm {
    /// Índice entre os pedidos disponíveis para entrega; -1 significa "nenhum".
    pub order_index: i32,
    pub phone: String,
    pub fee: String,
    pub notes: String,
    pub scheduled: String,
}

pub struct RentalView {
    pub title: String,
    pub status_label: String,
    pub summary: String,
    pub period_text: String,
    pub total_amount: String,
    pub paid_amount: String,
    pub payment_status_label: String,
    pub outstanding_units: String,
    pub lines: Vec<RentalLineRow>,
    pub line_options: Vec<SharedString>,
    pub payments: Vec<PaymentRow>,
    pub can_pickup: bool,
    pub can_return: bool,
    pub can_pay: bool,
    pub remaining_amount: String,
    pub can_cancel: bool,
    pub is_closed: bool,
}

pub struct DeliveryView {
    pub title: String,
    pub status_label: String,
    pub details: String,
    pub history: Vec<SharedString>,
    pub can_schedule: bool,
    pub can_assign: bool,
    pub can_depart: bool,
    pub needs_deliverer_to_depart: bool,
    pub can_complete: bool,
    pub can_fail: bool,
    pub can_cancel: bool,
    pub is_closed: bool,
}

// ---------- Funções auxiliares ----------

pub fn parse_datetime(field: &str, raw: &str) -> Result<NaiveDateTime, String> {
    NaiveDateTime::parse_from_str(raw.trim(), "%d/%m/%Y %H:%M")
        .map_err(|_| format!("informe '{field}' no formato dd/mm/aaaa hh:mm"))
}

fn parse_date(field: &str, raw: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(raw.trim(), "%d/%m/%Y")
        .map_err(|_| format!("informe '{field}' no formato dd/mm/aaaa"))
}

fn fmt_dt(value: NaiveDateTime) -> String {
    value.format("%d/%m/%Y %H:%M").to_string()
}

fn rental_status_text(status: RentalStatus, late: bool) -> &'static str {
    match status {
        RentalStatus::Reserved => "Reservada",
        RentalStatus::Active if late => "Atrasada",
        RentalStatus::Active => "Retirada",
        RentalStatus::Closed => "Encerrada",
        RentalStatus::Cancelled => "Cancelada",
    }
}

fn delivery_status_text(status: DeliveryStatus) -> &'static str {
    match status {
        DeliveryStatus::AwaitingScheduling => "Aguardando agendamento",
        DeliveryStatus::Scheduled => "Agendada",
        DeliveryStatus::OutForDelivery => "Saiu para entrega",
        DeliveryStatus::Delivered => "Entregue",
        DeliveryStatus::NotDelivered => "Não entregue",
        DeliveryStatus::Cancelled => "Cancelada",
    }
}

fn item_name(items: &[RentalItem], id: Uuid) -> String {
    items
        .iter()
        .find(|item| item.id() == id)
        .map(|item| item.data().name.clone())
        .unwrap_or_else(|| "—".to_owned())
}

fn deliverer_name(deliverers: &[Deliverer], id: Uuid) -> String {
    deliverers
        .iter()
        .find(|deliverer| deliverer.id() == id)
        .map(|deliverer| deliverer.data().name.clone())
        .unwrap_or_else(|| "—".to_owned())
}

fn rental_item_row(item: &RentalItem) -> RentalItemRow {
    let data = item.data();
    let status = if item.is_active() { "Ativo" } else { "Inativo" };
    RentalItemRow {
        id: item.id().to_string().into(),
        name: data.name.as_str().into(),
        category: data.category.as_str().into(),
        price: data.rental_price.to_string().into(),
        total: item.total_quantity().to_string().into(),
        status: status.into(),
    }
}

fn deliverer_row(deliverer: &Deliverer) -> DelivererRow {
    let data = deliverer.data();
    let status = if deliverer.is_active() { "Ativo" } else { "Inativo" };
    DelivererRow {
        id: deliverer.id().to_string().into(),
        name: data.name.as_str().into(),
        phone: data.phone.as_str().into(),
        document: data.document.clone().unwrap_or_default().into(),
        status: status.into(),
    }
}

fn rental_line_input(line: &DraftLine) -> Result<RentalLineInput, String> {
    Ok(RentalLineInput {
        rental_item_id: parse_id(&line.item_id)?,
        quantity: parse_int("quantidade", &line.quantity)?,
        unit_price: parse_money("valor unitário", &line.price)?,
    })
}

// ---------- Ações do controlador ----------

impl Controller {
    // ----- Itens de locação -----

    fn all_rental_items(&mut self) -> Result<Vec<RentalItem>, String> {
        Rentals::new(&mut self.db, &self.clock)
            .list_items(false)
            .map_err(msg)
    }

    fn active_rental_items(&mut self) -> Result<Vec<RentalItem>, String> {
        Rentals::new(&mut self.db, &self.clock)
            .list_items(true)
            .map_err(msg)
    }

    pub fn rental_item_rows(&mut self) -> Result<Vec<RentalItemRow>, String> {
        Ok(self.all_rental_items()?.iter().map(rental_item_row).collect())
    }

    pub fn rental_item_options(&mut self) -> Result<Vec<SharedString>, String> {
        Ok(self
            .active_rental_items()?
            .iter()
            .map(|item| SharedString::from(item.data().name.as_str()))
            .collect())
    }

    pub fn save_rental_item(&mut self, form: RentalItemForm) -> Result<String, String> {
        let data = RentalItemData {
            name: form.name,
            description: form.description,
            category: form.category,
            rental_price: parse_money("valor da locação", &form.price)?,
            notes: form.notes,
        };
        if form.id.trim().is_empty() {
            let initial = parse_int("quantidade total", &form.initial_total)?;
            Rentals::new(&mut self.db, &self.clock)
                .register_item(data, initial)
                .map_err(msg)?;
            Ok("Item de locação cadastrado.".to_owned())
        } else {
            let id = parse_id(&form.id)?;
            Rentals::new(&mut self.db, &self.clock)
                .update_item(id, data)
                .map_err(msg)?;
            Ok("Item de locação atualizado.".to_owned())
        }
    }

    pub fn load_rental_item(&mut self, item_id: &str) -> Result<RentalItemForm, String> {
        let id = parse_id(item_id)?;
        let item = Rentals::new(&mut self.db, &self.clock)
            .get_item(id)
            .map_err(msg)?;
        let data = item.data();
        Ok(RentalItemForm {
            id: item.id().to_string(),
            name: data.name.clone(),
            description: data.description.clone(),
            category: data.category.clone(),
            price: plain_money(data.rental_price),
            notes: data.notes.clone(),
            initial_total: String::new(),
        })
    }

    pub fn toggle_rental_item(&mut self, item_id: &str) -> Result<String, String> {
        let id = parse_id(item_id)?;
        let mut rentals = Rentals::new(&mut self.db, &self.clock);
        let current = rentals.get_item(id).map_err(msg)?;
        let active = !current.is_active();
        rentals.set_item_active(id, active).map_err(msg)?;
        let text = if active {
            "Item ativado."
        } else {
            "Item desativado."
        };
        Ok(text.to_owned())
    }

    /// Adiciona unidades (`add = true`) ou dá baixa em unidades (`add = false`).
    pub fn change_rental_units(
        &mut self,
        item_id: &str,
        units: &str,
        reason: &str,
        add: bool,
    ) -> Result<String, String> {
        let id = parse_id(item_id)?;
        let quantity = parse_int("quantidade", units)?;
        let mut rentals = Rentals::new(&mut self.db, &self.clock);
        if add {
            rentals.add_units(id, quantity, reason).map_err(msg)?;
            Ok("Unidades adicionadas ao estoque de locação.".to_owned())
        } else {
            rentals.write_off(id, quantity, reason).map_err(msg)?;
            Ok("Baixa registrada.".to_owned())
        }
    }

    // ----- Locações -----

    pub fn rental_rows(&mut self) -> Result<Vec<RentalRow>, String> {
        self.rental_rows_filtered("", 0)
    }

    /// Lista locações com busca parcial (número ou cliente) e filtro de situação:
    /// `0` = Todas, `1` = Atrasadas, `2` = Retiradas, `3` = Reservadas, `4` = Encerradas.
    pub fn rental_rows_filtered(
        &mut self,
        search: &str,
        status_filter: i32,
    ) -> Result<Vec<RentalRow>, String> {
        self.load_lookups()?;
        let summaries = Rentals::new(&mut self.db, &self.clock)
            .list_summaries(&RentalFilter::default())
            .map_err(msg)?;
        let needle = search_key(search.trim());

        let rows = summaries
            .iter()
            .rev()
            .filter(|summary| match status_filter {
                1 => summary.late,
                2 => summary.rental.status() == RentalStatus::Active,
                3 => summary.rental.status() == RentalStatus::Reserved,
                4 => summary.rental.status() == RentalStatus::Closed,
                _ => true,
            })
            .filter(|summary| {
                if needle.is_empty() {
                    return true;
                }
                let number = search_key(summary.rental.number());
                let customer = search_key(&self.customer_name(summary.rental.customer_id()));
                number.contains(&needle) || customer.contains(&needle)
            })
            .map(|summary| {
                let rental = &summary.rental;
                let period = rental.period();
                RentalRow {
                    id: rental.id().to_string().into(),
                    number: rental.number().into(),
                    customer: self.customer_name(rental.customer_id()).into(),
                    status: rental_status_text(rental.status(), summary.late).into(),
                    period: format!("{} → {}", fmt_dt(period.start()), fmt_dt(period.end())).into(),
                    total: summary.total.to_string().into(),
                    balance: summary.balance.to_string().into(),
                }
            })
            .collect();
        Ok(rows)
    }

    /// Valida uma linha do rascunho e devolve a linha pronta para exibição.
    pub fn rental_draft_line(
        &mut self,
        item_index: i32,
        quantity: &str,
        price: &str,
    ) -> Result<DraftLineRow, String> {
        let items = self.active_rental_items()?;
        let item = usize::try_from(item_index)
            .ok()
            .and_then(|position| items.get(position))
            .ok_or_else(|| "selecione o item de locação".to_owned())?;

        let quantity_value = parse_int("quantidade", quantity)?;
        if quantity_value <= 0 {
            return Err("a quantidade deve ser maior que zero".to_owned());
        }
        let unit_price = match price.trim() {
            "" => item.data().rental_price,
            _ => parse_money("valor unitário", price)?,
        };
        let units = u32::try_from(quantity_value).map_err(msg)?;
        let total = unit_price.checked_mul_qty(units).map_err(msg)?;

        Ok(DraftLineRow {
            index: 0,
            item_id: item.id().to_string().into(),
            item: item.data().name.as_str().into(),
            quantity: quantity_value.to_string().into(),
            price: unit_price.to_string().into(),
            total: total.to_string().into(),
        })
    }

    pub fn create_rental(&mut self, form: RentalForm, lines: &[DraftLine]) -> Result<String, String> {
        let customer_id = self
            .customer_at(form.customer_index)
            .ok_or_else(|| "selecione o cliente".to_owned())?;
        let pickup = parse_datetime("retirada", &form.pickup)?;
        let expected = parse_datetime("devolução prevista", &form.expected)?;
        let discount = match form.discount.trim() {
            "" => Money::ZERO,
            _ => parse_money("desconto da locação", &form.discount)?,
        };
        let inputs = lines
            .iter()
            .map(rental_line_input)
            .collect::<Result<Vec<_>, String>>()?;

        let rental = Rentals::new(&mut self.db, &self.clock)
            .create(customer_id, pickup, expected, discount, inputs)
            .map_err(msg)?;
        Ok(format!("Locação {} criada.", rental.number()))
    }

    pub fn load_rental(&mut self, rental_id: &str) -> Result<RentalView, String> {
        let id = parse_id(rental_id)?;
        let summary = Rentals::new(&mut self.db, &self.clock)
            .summary(id)
            .map_err(msg)?;
        let items = self.all_rental_items()?;
        let rental = &summary.rental;

        let lines: Vec<RentalLineRow> = rental
            .lines()
            .iter()
            .enumerate()
            .map(|(index, line)| RentalLineRow {
                index: index as i32,
                item: item_name(&items, line.rental_item_id()).into(),
                quantity: line.quantity().to_string().into(),
                returned: line.returned().to_string().into(),
                damaged: line.damaged().to_string().into(),
                lost: line.lost().to_string().into(),
                outstanding: line.outstanding().to_string().into(),
            })
            .collect();

        let line_options: Vec<SharedString> = lines
            .iter()
            .map(|line| {
                SharedString::from(format!("{} — pendentes {}", line.item, line.outstanding))
            })
            .collect();

        let period = rental.period();
        let status = rental_status_text(rental.status(), summary.late);
        let summary_text = format!(
            "Situação: {} | Período: {} a {} | Total: {} | Recebido: {} | Saldo: {} | Pagamento: {} | Unidades em aberto: {}",
            status,
            fmt_dt(period.start()),
            fmt_dt(period.end()),
            summary.total,
            summary.received,
            summary.balance,
            payment_label(summary.payment_status),
            summary.outstanding_units,
        );

        let can_pickup = rental.status() == RentalStatus::Reserved;
        let can_return =
            rental.status() == RentalStatus::Active && summary.outstanding_units > 0;
        let can_pay =
            rental.status() != RentalStatus::Cancelled && summary.balance > Money::ZERO;
        let can_cancel = rental.status() == RentalStatus::Reserved;
        let is_closed = matches!(rental.status(), RentalStatus::Closed | RentalStatus::Cancelled);

        Ok(RentalView {
            title: format!(
                "Locação {} — {}",
                rental.number(),
                self.customer_name(rental.customer_id())
            ),
            status_label: status.to_owned(),
            summary: summary_text,
            period_text: format!("{} a {}", fmt_dt(period.start()), fmt_dt(period.end())),
            total_amount: summary.total.to_string(),
            paid_amount: summary.received.to_string(),
            payment_status_label: payment_label(summary.payment_status).to_owned(),
            outstanding_units: summary.outstanding_units.to_string(),
            lines,
            line_options,
            payments: summary.payments.iter().map(payment_row).collect(),
            can_pickup,
            can_return,
            can_pay,
            remaining_amount: plain_money(summary.balance),
            can_cancel,
            is_closed,
        })
    }

    /// Locações não canceladas com saldo pendente, para a tela Pagamentos.
    pub fn rental_balance_rows(&mut self) -> Result<Vec<BalanceRow>, String> {
        self.load_lookups()?;
        let summaries = Rentals::new(&mut self.db, &self.clock)
            .list_summaries(&RentalFilter::default())
            .map_err(msg)?;

        let rows = summaries
            .iter()
            .filter(|summary| {
                summary.rental.status() != RentalStatus::Cancelled && summary.balance > Money::ZERO
            })
            .map(|summary| {
                let rental = &summary.rental;
                BalanceRow {
                    id: rental.id().to_string().into(),
                    number: rental.number().into(),
                    customer: self.customer_name(rental.customer_id()).into(),
                    total: summary.total.to_string().into(),
                    balance: summary.balance.to_string().into(),
                }
            })
            .collect();
        Ok(rows)
    }

    /// Visão de pagamento de uma locação para a tela Pagamentos.
    pub fn load_rental_payment_view(&mut self, rental_id: &str) -> Result<PaymentView, String> {
        self.load_lookups()?;
        let id = parse_id(rental_id)?;
        let summary = Rentals::new(&mut self.db, &self.clock)
            .summary(id)
            .map_err(msg)?;
        let has_balance =
            summary.rental.status() != RentalStatus::Cancelled && summary.balance > Money::ZERO;

        Ok(PaymentView {
            title: format!(
                "Locação {} — {}",
                summary.rental.number(),
                self.customer_name(summary.rental.customer_id())
            ),
            summary: format!(
                "Total: {} | Recebido: {} | Saldo: {} | Situação: {}",
                summary.total,
                summary.received,
                summary.balance,
                payment_label(summary.payment_status)
            ),
            history: summary.payments.iter().map(payment_row).collect(),
            has_balance,
            remaining_amount: plain_money(summary.balance),
        })
    }

    pub fn rental_pick_up(&mut self, rental_id: &str) -> Result<String, String> {
        let id = parse_id(rental_id)?;
        Rentals::new(&mut self.db, &self.clock)
            .pick_up(id)
            .map_err(msg)?;
        Ok("Locação retirada.".to_owned())
    }

    pub fn rental_cancel(&mut self, rental_id: &str, reason: &str) -> Result<String, String> {
        let id = parse_id(rental_id)?;
        Rentals::new(&mut self.db, &self.clock)
            .cancel(id, reason)
            .map_err(msg)?;
        Ok("Locação cancelada.".to_owned())
    }

    pub fn rental_register_return(
        &mut self,
        rental_id: &str,
        line_index: i32,
        returned: &str,
        damaged: &str,
        lost: &str,
        notes: &str,
    ) -> Result<String, String> {
        let id = parse_id(rental_id)?;
        let rental = Rentals::new(&mut self.db, &self.clock)
            .get(id)
            .map_err(msg)?;
        let position = usize::try_from(line_index)
            .map_err(|_| "selecione a linha da locação".to_owned())?;
        let line = rental
            .lines()
            .get(position)
            .ok_or_else(|| "selecione a linha da locação".to_owned())?;

        let input = ReturnLineInput {
            line_id: line.id(),
            returned: parse_int("devolvidas", returned)?,
            damaged: parse_int("danificadas", damaged)?,
            lost: parse_int("perdidas", lost)?,
            notes: notes.to_owned(),
        };
        Rentals::new(&mut self.db, &self.clock)
            .register_return(id, vec![input])
            .map_err(msg)?;
        Ok("Devolução registrada.".to_owned())
    }

    /// Registra a devolução integral em bom estado de todas as unidades pendentes da locação em um clique.
    pub fn rental_return_all_good(&mut self, rental_id: &str) -> Result<String, String> {
        let id = parse_id(rental_id)?;
        let rental = Rentals::new(&mut self.db, &self.clock)
            .get(id)
            .map_err(msg)?;
        let inputs: Vec<ReturnLineInput> = rental
            .lines()
            .iter()
            .filter(|line| line.outstanding() > 0)
            .map(|line| ReturnLineInput {
                line_id: line.id(),
                returned: line.outstanding(),
                damaged: 0,
                lost: 0,
                notes: String::new(),
            })
            .collect();
        if inputs.is_empty() {
            return Err("não há unidades pendentes para devolver".to_owned());
        }
        Rentals::new(&mut self.db, &self.clock)
            .register_return(id, inputs)
            .map_err(msg)?;
        Ok("Todas as unidades devolvidas em bom estado. Locação encerrada.".to_owned())
    }

    pub fn rental_pay(
        &mut self,
        rental_id: &str,
        method_index: i32,
        amount: &str,
        notes: &str,
    ) -> Result<String, String> {
        self.rental_pay_in_account(rental_id, method_index, amount, notes, 0)
    }

    pub fn rental_pay_in_account(
        &mut self,
        rental_id: &str,
        method_index: i32,
        amount: &str,
        notes: &str,
        account_index: i32,
    ) -> Result<String, String> {
        let id = parse_id(rental_id)?;
        let value = parse_money("valor do pagamento", amount)?;
        let account_id = self.payment_account_id(account_index)?;
        Rentals::new(&mut self.db, &self.clock)
            .register_payment_in_account(
                id,
                payment_method_from_index(method_index),
                value,
                notes,
                account_id,
            )
            .map_err(msg)?;
        Ok("Pagamento registrado e lançado no fluxo de caixa.".to_owned())
    }

    /// Monta os dados estruturados do Termo de Responsabilidade de uma locação.
    pub fn rental_term_data(&mut self, rental_id: &str) -> Result<RentalTermData, String> {
        self.load_lookups()?;
        let id = parse_id(rental_id)?;
        let summary = Rentals::new(&mut self.db, &self.clock)
            .summary(id)
            .map_err(msg)?;
        let items_catalog = self.all_rental_items()?;
        let rental = &summary.rental;

        let customer = self
            .customers
            .iter()
            .find(|c| c.id() == rental.customer_id());

        let customer_name = customer
            .map(|c| c.data().name.clone())
            .unwrap_or_else(|| "Cliente não identificado".to_owned());
        let customer_document = customer.and_then(|c| c.data().document.clone());
        let customer_phone =
            customer.and_then(|c| c.data().phone.clone().or_else(|| c.data().whatsapp.clone()));
        let customer_address = customer.and_then(|c| {
            c.data()
                .address
                .as_ref()
                .map(|a| format!("{}, {} — {}", a.street(), a.neighborhood(), a.city()))
        });

        let items = rental
            .lines()
            .iter()
            .map(|line| {
                let catalog_item = items_catalog
                    .iter()
                    .find(|item| item.id() == line.rental_item_id());
                let name = catalog_item
                    .map(|item| item.data().name.clone())
                    .unwrap_or_else(|| "Item de locação".to_owned());
                let description = catalog_item
                    .map(|item| item.data().description.clone())
                    .unwrap_or_default();
                let line_total = line.gross().map_err(msg)?;
                Ok(RentalTermItem {
                    name,
                    description,
                    quantity: line.quantity(),
                    unit_price: line.unit_price(),
                    line_total,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;

        let subtotal = rental.gross_total().map_err(msg)?;
        let period = rental.period();

        Ok(RentalTermData {
            rental_number: rental.number().to_owned(),
            status_label: rental_status_text(rental.status(), summary.late).to_owned(),
            issued_at: self.clock.now(),
            period_start: period.start(),
            period_end: period.end(),
            picked_up_at: rental.picked_up_at(),
            customer_name,
            customer_document,
            customer_phone,
            customer_address,
            items,
            subtotal,
            discount: rental.discount(),
            total: summary.total,
            paid: summary.received,
            balance: summary.balance,
        })
    }

    /// Gera o Termo de Responsabilidade em HTML (A4) e abre no navegador padrão para impressão.
    pub fn print_rental_term(&mut self, rental_id: &str) -> Result<String, String> {
        let data = self.rental_term_data(rental_id)?;
        let base_dir = self
            .config
            .database_path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let issuer = IssuerService::new(&mut self.db, &self.clock)
            .get()
            .map_err(msg)?;
        let issuer_info = IssuerPrintInfo::from_issuer(issuer.as_ref());
        let path = rental_term::print_rental_term_with_issuer_in_browser(
            &data,
            &base_dir,
            &issuer_info,
        )?;
        Ok(format!(
            "Termo de responsabilidade da locação {} aberto para impressão ({}).",
            data.rental_number,
            path.display()
        ))
    }

    // ----- Entregadores -----

    fn active_deliverers(&mut self) -> Result<Vec<Deliverer>, String> {
        Deliveries::new(&mut self.db, &self.clock)
            .list_deliverers(true)
            .map_err(msg)
    }

    pub fn deliverer_rows(&mut self) -> Result<Vec<DelivererRow>, String> {
        let deliverers = Deliveries::new(&mut self.db, &self.clock)
            .list_deliverers(false)
            .map_err(msg)?;
        Ok(deliverers.iter().map(deliverer_row).collect())
    }

    pub fn deliverer_options(&mut self) -> Result<Vec<SharedString>, String> {
        Ok(self
            .active_deliverers()?
            .iter()
            .map(|deliverer| SharedString::from(deliverer.data().name.as_str()))
            .collect())
    }

    pub fn load_deliverer(&mut self, deliverer_id: &str) -> Result<DelivererForm, String> {
        let id = parse_id(deliverer_id)?;
        let deliverer = Deliveries::new(&mut self.db, &self.clock)
            .get_deliverer(id)
            .map_err(msg)?;
        let data = deliverer.data();
        Ok(DelivererForm {
            id: deliverer.id().to_string(),
            name: data.name.clone(),
            phone: data.phone.clone(),
            document: data.document.clone().unwrap_or_default(),
            notes: data.notes.clone(),
        })
    }

    pub fn save_deliverer(&mut self, form: DelivererForm) -> Result<String, String> {
        let data = DelivererData {
            name: form.name,
            phone: form.phone,
            document: non_empty(&form.document),
            notes: form.notes,
        };
        if form.id.trim().is_empty() {
            Deliveries::new(&mut self.db, &self.clock)
                .register_deliverer(data)
                .map_err(msg)?;
            Ok("Entregador cadastrado.".to_owned())
        } else {
            let id = parse_id(&form.id)?;
            Deliveries::new(&mut self.db, &self.clock)
                .update_deliverer(id, data)
                .map_err(msg)?;
            Ok("Entregador atualizado.".to_owned())
        }
    }

    pub fn toggle_deliverer(&mut self, deliverer_id: &str) -> Result<String, String> {
        let id = parse_id(deliverer_id)?;
        let mut deliveries = Deliveries::new(&mut self.db, &self.clock);
        let current = deliveries.get_deliverer(id).map_err(msg)?;
        let active = !current.is_active();
        deliveries.set_deliverer_active(id, active).map_err(msg)?;
        let text = if active {
            "Entregador ativado."
        } else {
            "Entregador desativado."
        };
        Ok(text.to_owned())
    }

    // ----- Entregas -----

    /// Pedidos confirmados com entrega, com venda ativa e sem entrega registrada.
    fn pending_delivery_orders(&mut self) -> Result<Vec<Order>, String> {
        let orders = Orders::new(&mut self.db, &self.clock)
            .list(&OrderFilter {
                status: Some(OrderStatus::Confirmed),
                ..OrderFilter::default()
            })
            .map_err(msg)?;
        let sales = Sales::new(&mut self.db, &self.clock)
            .list(&SaleFilter::default())
            .map_err(msg)?;
        let sold: HashSet<Uuid> = sales
            .iter()
            .filter(|sale| sale.status() != SaleStatus::Cancelled)
            .map(|sale| sale.order_id())
            .collect();
        let deliveries = Deliveries::new(&mut self.db, &self.clock)
            .search(&DeliveryFilter::default())
            .map_err(msg)?;
        let scheduled: HashSet<Uuid> = deliveries.iter().map(|delivery| delivery.order_id()).collect();

        Ok(orders
            .into_iter()
            .filter(|order| {
                order.receive_mode() == ReceiveMode::Delivery
                    && sold.contains(&order.id())
                    && !scheduled.contains(&order.id())
            })
            .collect())
    }

    pub fn delivery_order_options(&mut self) -> Result<Vec<SharedString>, String> {
        let orders = self.pending_delivery_orders()?;
        let mut options = Vec::with_capacity(orders.len());
        for order in &orders {
            let total = order.total().map_err(msg)?;
            options.push(SharedString::from(format!(
                "{} — {}",
                self.customer_name(order.customer_id()),
                total
            )));
        }
        Ok(options)
    }

    /// Retorna o índice do pedido de uma venda na lista de pedidos pendentes de entrega, ou -1.
    pub fn delivery_order_index_for_sale(&mut self, sale_id: &str) -> Result<i32, String> {
        let id = parse_id(sale_id)?;
        let sale = Sales::new(&mut self.db, &self.clock)
            .get(id)
            .map_err(msg)?;
        let orders = self.pending_delivery_orders()?;
        Ok(orders
            .iter()
            .position(|order| order.id() == sale.order_id())
            .map(|position| position as i32)
            .unwrap_or(-1))
    }

    fn customer_contact(&self, customer_id: Uuid) -> Option<String> {
        self.customers
            .iter()
            .find(|customer| customer.id() == customer_id)
            .and_then(|customer| {
                let data = customer.data();
                data.phone.clone().or_else(|| data.whatsapp.clone())
            })
    }

    pub fn create_delivery(&mut self, form: NewDeliveryForm) -> Result<String, String> {
        let (_, text) = self.create_delivery_and_open(form)?;
        Ok(text)
    }

    /// Cria a entrega e devolve `(delivery_id, mensagem)` para abri-la imediatamente na tela.
    pub fn create_delivery_and_open(
        &mut self,
        form: NewDeliveryForm,
    ) -> Result<(String, String), String> {
        let orders = self.pending_delivery_orders()?;
        let order = usize::try_from(form.order_index)
            .ok()
            .and_then(|position| orders.get(position))
            .ok_or_else(|| "selecione o pedido".to_owned())?;

        let phone = non_empty(&form.phone)
            .or_else(|| self.customer_contact(order.customer_id()))
            .ok_or_else(|| "informe o telefone de contato".to_owned())?;
        let fee = match form.fee.trim() {
            "" => Money::ZERO,
            _ => parse_money("valor da entrega", &form.fee)?,
        };
        let scheduled_for = non_empty(&form.scheduled)
            .map(|text| parse_datetime("agendamento", &text))
            .transpose()?;

        let delivery = Deliveries::new(&mut self.db, &self.clock)
            .create_for_order(
                order.id(),
                NewDeliveryInput {
                    contact_phone: phone,
                    fee,
                    notes: form.notes,
                    scheduled_for,
                },
            )
            .map_err(msg)?;
        Ok((
            delivery.id().to_string(),
            "Entrega criada. Agora você pode agendar ou atribuir um entregador.".to_owned(),
        ))
    }

    /// `view_index`: 0 = lista geral, 1 = agenda diária, 2 = agenda semanal.
    /// Data vazia significa hoje.
    pub fn delivery_rows(&mut self, view_index: i32, date: &str) -> Result<Vec<DeliveryRow>, String> {
        let day = if date.trim().is_empty() {
            self.now().date()
        } else {
            parse_date("data", date)?
        };

        let result = match view_index {
            1 => Deliveries::new(&mut self.db, &self.clock).daily_agenda(day),
            2 => Deliveries::new(&mut self.db, &self.clock).weekly_agenda(day),
            _ => Deliveries::new(&mut self.db, &self.clock).search(&DeliveryFilter::default()),
        };
        let deliveries = result.map_err(msg)?;

        let deliverers = Deliveries::new(&mut self.db, &self.clock)
            .list_deliverers(false)
            .map_err(msg)?;
        let active_assignments = Deliveries::new(&mut self.db, &self.clock)
            .active_assignments()
            .map_err(msg)?;

        let rows = deliveries
            .iter()
            .map(|delivery| {
                let deliverer = match active_assignments.get(&delivery.id()) {
                    Some(&deliverer_id) => deliverer_name(&deliverers, deliverer_id),
                    None if delivery.is_closed() => "—".to_owned(),
                    None => "aguardando entregador".to_owned(),
                };
                DeliveryRow {
                    id: delivery.id().to_string().into(),
                    schedule: delivery
                        .scheduled_for()
                        .map(fmt_dt)
                        .unwrap_or_else(|| "sem data".to_owned())
                        .into(),
                    customer: self.customer_name(delivery.customer_id()).into(),
                    status: delivery_status_text(delivery.status()).into(),
                    deliverer: deliverer.into(),
                    fee: delivery.fee().to_string().into(),
                }
            })
            .collect();
        Ok(rows)
    }

    pub fn delivery_panel_cards(&mut self) -> Result<Vec<DashCard>, String> {
        let panel = Deliveries::new(&mut self.db, &self.clock)
            .panel()
            .map_err(msg)?;
        Ok(vec![
            card("Entregas do dia", panel.today),
            card("Próximas entregas (2 h)", panel.upcoming),
            card("Entregas atrasadas", panel.overdue),
            card("Aguardando entregador", panel.awaiting_deliverer),
            card("Atribuídas", panel.assigned),
            card("Em andamento", panel.in_progress),
            card("Concluídas", panel.completed),
            card("Não realizadas", panel.not_delivered),
            card("Canceladas", panel.cancelled),
        ])
    }

    pub fn load_delivery(&mut self, delivery_id: &str) -> Result<DeliveryView, String> {
        let id = parse_id(delivery_id)?;
        let delivery = Deliveries::new(&mut self.db, &self.clock)
            .get(id)
            .map_err(msg)?;
        let history = Deliveries::new(&mut self.db, &self.clock)
            .history(id)
            .map_err(msg)?;
        let deliverers = Deliveries::new(&mut self.db, &self.clock)
            .list_deliverers(false)
            .map_err(msg)?;

        let deliverer = match history.assignments.iter().find(|a| a.is_active()) {
            Some(assignment) => deliverer_name(&deliverers, assignment.deliverer_id()),
            None => "nenhum".to_owned(),
        };
        let destination = delivery.destination();
        let notes = if delivery.notes().is_empty() {
            "—"
        } else {
            delivery.notes()
        };

        let details = format!(
            "Cliente: {}\nEndereço: {}, {} — {}\nContato: {}\nTaxa: {}\nSituação: {}\nAgendada para: {}\nEntregador: {}\nRecebido por: {}\nMotivo da não entrega: {}\nMotivo do cancelamento: {}\nObservações: {}",
            self.customer_name(delivery.customer_id()),
            destination.street(),
            destination.neighborhood(),
            destination.city(),
            delivery.contact_phone(),
            delivery.fee(),
            delivery_status_text(delivery.status()),
            delivery
                .scheduled_for()
                .map(fmt_dt)
                .unwrap_or_else(|| "sem data".to_owned()),
            deliverer,
            delivery.received_by().unwrap_or("—"),
            delivery.failure_reason().unwrap_or("—"),
            delivery.cancelled_reason().unwrap_or("—"),
            notes,
        );

        let mut lines: Vec<SharedString> = Vec::new();
        for change in &history.status_changes {
            let from = change.from.map(delivery_status_text).unwrap_or("criada");
            let note = if change.note.is_empty() {
                String::new()
            } else {
                format!(" — {}", change.note)
            };
            lines.push(SharedString::from(format!(
                "{}: {} → {}{}",
                fmt_dt(change.changed_at),
                from,
                delivery_status_text(change.to),
                note
            )));
        }
        for schedule in &history.schedules {
            lines.push(SharedString::from(format!(
                "{}: agendada para {}",
                fmt_dt(schedule.recorded_at),
                fmt_dt(schedule.scheduled_for)
            )));
        }

        let has_active_assignment = history.assignments.iter().any(|a| a.is_active());
        let status = delivery.status();
        let status_label = delivery_status_text(status).to_owned();
        let is_closed = delivery.is_closed();
        let can_schedule = status.can_transition_to(DeliveryStatus::Scheduled);
        let can_assign = !is_closed;
        let can_depart =
            status.can_transition_to(DeliveryStatus::OutForDelivery) && has_active_assignment;
        let needs_deliverer_to_depart =
            status == DeliveryStatus::Scheduled && !has_active_assignment;
        let can_complete = status.can_transition_to(DeliveryStatus::Delivered);
        let can_fail = status.can_transition_to(DeliveryStatus::NotDelivered);
        let can_cancel = status.can_transition_to(DeliveryStatus::Cancelled);

        Ok(DeliveryView {
            title: format!("Entrega — {}", self.customer_name(delivery.customer_id())),
            status_label,
            details,
            history: lines,
            can_schedule,
            can_assign,
            can_depart,
            needs_deliverer_to_depart,
            can_complete,
            can_fail,
            can_cancel,
            is_closed,
        })
    }

    pub fn schedule_delivery(&mut self, delivery_id: &str, when: &str) -> Result<String, String> {
        let id = parse_id(delivery_id)?;
        let when = parse_datetime("agendamento", when)?;
        Deliveries::new(&mut self.db, &self.clock)
            .schedule(id, when)
            .map_err(msg)?;
        Ok("Entrega agendada.".to_owned())
    }

    pub fn assign_delivery(&mut self, delivery_id: &str, deliverer_index: i32) -> Result<String, String> {
        let id = parse_id(delivery_id)?;
        let deliverers = self.active_deliverers()?;
        let deliverer = usize::try_from(deliverer_index)
            .ok()
            .and_then(|position| deliverers.get(position))
            .ok_or_else(|| "selecione o entregador".to_owned())?;
        Deliveries::new(&mut self.db, &self.clock)
            .assign(id, deliverer.id())
            .map_err(msg)?;
        Ok("Entregador atribuído.".to_owned())
    }

    pub fn depart_delivery(&mut self, delivery_id: &str) -> Result<String, String> {
        let id = parse_id(delivery_id)?;
        Deliveries::new(&mut self.db, &self.clock)
            .depart(id)
            .map_err(msg)?;
        Ok("Entrega em rota.".to_owned())
    }

    pub fn complete_delivery(
        &mut self,
        delivery_id: &str,
        received_by: &str,
        notes: &str,
    ) -> Result<String, String> {
        let id = parse_id(delivery_id)?;
        Deliveries::new(&mut self.db, &self.clock)
            .complete(id, received_by, notes)
            .map_err(msg)?;
        Ok("Entrega concluída.".to_owned())
    }

    pub fn fail_delivery(&mut self, delivery_id: &str, reason: &str) -> Result<String, String> {
        let id = parse_id(delivery_id)?;
        Deliveries::new(&mut self.db, &self.clock)
            .fail(id, reason)
            .map_err(msg)?;
        Ok("Não entrega registrada.".to_owned())
    }

    pub fn cancel_delivery(&mut self, delivery_id: &str, reason: &str) -> Result<String, String> {
        let id = parse_id(delivery_id)?;
        Deliveries::new(&mut self.db, &self.clock)
            .cancel(id, reason)
            .map_err(msg)?;
        Ok("Entrega cancelada.".to_owned())
    }
}

/// Separa `"dd/mm/aaaa hh:mm"` em `(data, hora)`.
pub fn split_datetime_parts(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    if let Some((d, t)) = trimmed.split_once(' ') {
        (d.trim().to_owned(), t.trim().to_owned())
    } else if trimmed.contains(':') {
        (String::new(), trimmed.to_owned())
    } else {
        (trimmed.to_owned(), String::new())
    }
}

/// Junta data (`dd/mm/aaaa`) e hora (`hh:mm`) no formato esperado pelo parser.
pub fn combine_datetime_parts(date: &str, time: &str) -> String {
    let d = date.trim();
    let t = time.trim();
    if d.is_empty() && t.is_empty() {
        String::new()
    } else if t.is_empty() {
        d.to_owned()
    } else if d.is_empty() {
        t.to_owned()
    } else {
        format!("{d} {t}")
    }
}

/// Tenta interpretar `"dd/mm/aaaa"` como `NaiveDate`.
pub fn parse_br_date(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw.trim(), "%d/%m/%Y").ok()
}

/// Avança ou retrocede `(year, month)` em `delta` meses (`+1` ou `-1`).
pub fn shift_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let zero_based = year * 12 + (month as i32 - 1) + delta;
    let new_year = zero_based.div_euclid(12);
    let new_month = (zero_based.rem_euclid(12) + 1) as u32;
    (new_year, new_month)
}

/// Gera a grade de 42 dias (6 semanas, Domingo a Sábado) para o calendário da tela de locação.
pub fn calendar_month_grid(
    year: i32,
    month: u32,
    today: NaiveDate,
    selected: Option<NaiveDate>,
) -> (String, Vec<CalendarDay>) {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(today);
    let month_name = match first.month() {
        1 => "Janeiro",
        2 => "Fevereiro",
        3 => "Março",
        4 => "Abril",
        5 => "Maio",
        6 => "Junho",
        7 => "Julho",
        8 => "Agosto",
        9 => "Setembro",
        10 => "Outubro",
        11 => "Novembro",
        _ => "Dezembro",
    };
    let title = format!("{month_name} {}", first.year());
    let offset = first.weekday().num_days_from_sunday() as i64;
    let grid_start = first - Duration::days(offset);

    let mut days = Vec::with_capacity(42);
    for i in 0..42 {
        let day = grid_start + Duration::days(i);
        days.push(CalendarDay {
            day_text: day.day().to_string().into(),
            date_str: day.format("%d/%m/%Y").to_string().into(),
            in_month: day.month() == first.month() && day.year() == first.year(),
            is_today: day == today,
            is_selected: selected == Some(day),
        });
    }
    (title, days)
}