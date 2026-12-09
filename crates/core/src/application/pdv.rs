use chrono::{Datelike, NaiveDateTime};
use uuid::Uuid;

use crate::domain::customer::{Customer, CustomerData, PersonType};
use crate::domain::errors::DomainError;
use crate::domain::order::{Order, OrderOrigin, ReceiveMode};
use crate::domain::payment::{Payment, PaymentMethod};
use crate::domain::stock::{StockMovement, StockOperation};
use crate::domain::repositories::CustomerFilter;
use crate::domain::sale::{self, Sale, SaleItem, SaleStatus};
use crate::domain::value_objects::Money;

use super::cash_flow;
use super::clock::Clock;
use super::error::AppError;
use super::orders::OrderItemInput;
use super::unit_of_work::{Transactor, UnitOfWork};

pub const WALK_IN_CUSTOMER_NAME: &str = "Consumidor Final";

/// Linha de item enviada pelo PDV para fechamento de venda rápida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdvItemInput {
    pub product_id: Uuid,
    pub quantity: i64,
    pub unit_price: Money,
    pub discount: Money,
}

/// Pagamento individual informado no fechamento do PDV (permite múltiplas formas).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdvPaymentInput {
    pub method: PaymentMethod,
    pub amount_tendered: Money,
    pub account_id: Option<Uuid>,
}

/// Dados necessários para concluir uma venda no PDV em operação única.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdvCheckoutInput {
    pub customer_id: Option<Uuid>,
    pub items: Vec<PdvItemInput>,
    pub order_discount: Money,
    pub payments: Vec<PdvPaymentInput>,
    pub notes: String,
}

/// Resumo retornado após o fechamento de uma venda no PDV.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdvCheckoutResult {
    pub sale_id: Uuid,
    pub sale_number: String,
    pub customer_name: String,
    pub subtotal: Money,
    pub discount: Money,
    pub total: Money,
    pub amount_paid: Money,
    pub amount_tendered: Money,
    pub change_due: Money,
    pub completed: bool,
}

/// Item formatado para exibição e impressão de recibo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptLine {
    pub product_name: String,
    pub sku: String,
    pub quantity: i64,
    pub unit_price: Money,
    pub discount: Money,
    pub line_total: Money,
}

/// Pagamento registrado exibido no recibo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptPayment {
    pub occurred_at: NaiveDateTime,
    pub method: PaymentMethod,
    pub amount: Money,
}

/// Dados completos de uma venda para geração de recibo (térmico 80mm ou A4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptData {
    pub sale_id: Uuid,
    pub sale_number: String,
    pub issued_at: NaiveDateTime,
    pub status: SaleStatus,
    pub customer_name: String,
    pub customer_document: Option<String>,
    pub customer_phone: Option<String>,
    pub items: Vec<ReceiptLine>,
    pub subtotal: Money,
    pub order_discount: Money,
    pub total: Money,
    pub payments: Vec<ReceiptPayment>,
    pub total_paid: Money,
    pub balance: Money,
    pub amount_tendered: Option<Money>,
    pub change_due: Option<Money>,
    pub notes: String,
}

/// Casos de uso do Ponto de Venda (PDV) e geração de recibos.
pub struct Pdv<'a, S> {
    store: &'a mut S,
    clock: &'a dyn Clock,
}

impl<'a, S> Pdv<'a, S> {
    pub fn new(store: &'a mut S, clock: &'a dyn Clock) -> Self {
        Self { store, clock }
    }
}

impl<S: Transactor> Pdv<'_, S> {
    /// Executa o fechamento completo de balcão em uma única unidade de trabalho:
    /// resolve/cria o cliente avulso se necessário, cria e confirma o pedido,
    /// gera a venda com baixa de estoque, registra o pagamento (com cálculo de troco
    /// para dinheiro) e conclui a venda quando quitada.
    pub fn checkout(&mut self, input: PdvCheckoutInput) -> Result<PdvCheckoutResult, AppError> {
        if input.items.is_empty() {
            return Err(DomainError::EmptySale.into());
        }

        let now = self.clock.now();
        let mut uow = self.store.begin()?;

        let customer = resolve_or_create_customer(&mut *uow, input.customer_id, now)?;

        let mut order = Order::create(
            Uuid::now_v7(),
            customer.id(),
            OrderOrigin::InPerson,
            ReceiveMode::Pickup,
            None,
            now,
        )?;
        let notes = input.notes.trim();
        if !notes.is_empty() {
            order.set_notes(notes, now)?;
        }

        let mut item_inputs = Vec::with_capacity(input.items.len());
        for line in &input.items {
            let product = uow
                .find_product(line.product_id)?
                .ok_or(AppError::NotFound("produto"))?;
            if !product.is_active() {
                return Err(DomainError::ProductInactive.into());
            }
            item_inputs.push(OrderItemInput {
                product_id: line.product_id,
                quantity: line.quantity,
                unit_price: line.unit_price,
                discount: line.discount,
            });
        }

        order.set_items(
            item_inputs
                .iter()
                .map(|i| {
                    crate::domain::order::OrderItem::new(
                        Uuid::now_v7(),
                        i.product_id,
                        i.quantity,
                        i.unit_price,
                        i.discount,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?,
            now,
        )?;
        order.set_order_discount(input.order_discount, now)?;
        order.confirm(now)?;
        uow.insert_order(&order)?;

        let year = now.year();
        let sequence = uow.next_sequence_value(&sale::sequence_name(year))?;
        let sale_number = sale::format_number(year, sequence);
        let reason = format!("PDV {sale_number}");

        let mut sale_items = Vec::with_capacity(order.items().len());
        for line in order.items() {
            let product = uow
                .find_product(line.product_id())?
                .ok_or(AppError::NotFound("produto"))?;
            let planned =
                product.plan_stock_operation(StockOperation::Exit { quantity: line.quantity() })?;
            let movement =
                StockMovement::new(Uuid::now_v7(), line.product_id(), &planned, &reason, None, now)?;
            uow.record_stock_movement(&movement, product.stock())?;
            sale_items.push(SaleItem::new(
                Uuid::now_v7(),
                line.product_id(),
                line.quantity(),
                line.unit_price(),
                line.discount(),
                movement.id(),
            )?);
        }

        let mut sale = Sale::confirm(
            Uuid::now_v7(),
            sale_number.clone(),
            order.id(),
            customer.id(),
            order.order_discount(),
            sale_items,
            now,
        )?;
        uow.insert_sale(&sale)?;

        let subtotal = sale.subtotal()?;
        let total = sale.total()?;

        let mut remaining = total;
        let mut total_paid = Money::ZERO;
        let mut total_tendered = Money::ZERO;
        let mut change_due = Money::ZERO;

        for entry in &input.payments {
            if entry.amount_tendered <= Money::ZERO {
                return Err(DomainError::NonPositivePayment.into());
            }
            total_tendered = total_tendered.checked_add(entry.amount_tendered)?;

            if remaining == Money::ZERO {
                return Err(DomainError::PaymentExceedsBalance {
                    balance: Money::ZERO,
                }
                .into());
            }

            let paid_for_entry = if entry.amount_tendered > remaining {
                if entry.method != PaymentMethod::Cash {
                    return Err(DomainError::PaymentExceedsBalance { balance: remaining }.into());
                }
                let entry_change = entry.amount_tendered.checked_sub(remaining)?;
                change_due = change_due.checked_add(entry_change)?;
                remaining
            } else {
                entry.amount_tendered
            };

            let payment_notes = if notes.is_empty() {
                "PDV".to_owned()
            } else {
                format!("PDV — {notes}")
            };
            let payment = Payment::new(
                Uuid::now_v7(),
                sale.id(),
                entry.method,
                paid_for_entry,
                now,
                &payment_notes,
            )?;
            uow.insert_payment(&payment)?;

            let cash_desc = format!("Venda PDV {sale_number}");
            cash_flow::record_payment_inflow(&mut *uow, &payment, entry.account_id, &cash_desc)?;

            total_paid = total_paid.checked_add(paid_for_entry)?;
            remaining = remaining.checked_sub(paid_for_entry)?;
        }

        let mut completed = false;
        if total_paid >= total {
            sale.complete(now)?;
            uow.update_sale(&sale)?;
            completed = true;
        }

        uow.commit()?;

        Ok(PdvCheckoutResult {
            sale_id: sale.id(),
            sale_number,
            customer_name: customer.data().name.clone(),
            subtotal,
            discount: order.order_discount(),
            total,
            amount_paid: total_paid,
            amount_tendered: total_tendered,
            change_due,
            completed,
        })
    }

    /// Monta os dados completos de recibo para qualquer venda registrada.
    pub fn receipt_data(
        &mut self,
        sale_id: Uuid,
        amount_tendered: Option<Money>,
        change_due: Option<Money>,
    ) -> Result<ReceiptData, AppError> {
        let uow = self.store.begin_read()?;
        let sale = uow
            .find_sale(sale_id)?
            .ok_or(AppError::NotFound("venda"))?;
        let customer = uow.find_customer(sale.customer_id())?;
        let order = uow.find_order(sale.order_id())?;
        let payments = uow.payments_for_sale(sale_id)?;

        let mut items = Vec::with_capacity(sale.items().len());
        for line in sale.items() {
            let product = uow.find_product(line.product_id())?;
            let (product_name, sku) = match product {
                Some(p) => (p.data().name.clone(), p.data().sku.clone()),
                None => ("Produto removido".to_owned(), String::new()),
            };
            let qty = u32::try_from(line.quantity()).map_err(|_| DomainError::Overflow)?;
            let line_total = line
                .unit_price()
                .checked_mul_qty(qty)?
                .checked_sub(line.discount())?;
            items.push(ReceiptLine {
                product_name,
                sku,
                quantity: line.quantity(),
                unit_price: line.unit_price(),
                discount: line.discount(),
                line_total,
            });
        }

        let total_paid = payments
            .iter()
            .try_fold(Money::ZERO, |acc, p| acc.checked_add(p.amount()))?;
        let subtotal = sale.subtotal()?;
        let total = sale.total()?;
        let balance = if total > total_paid {
            total.checked_sub(total_paid)?
        } else {
            Money::ZERO
        };

        let receipt_payments = payments
            .iter()
            .map(|p| ReceiptPayment {
                occurred_at: p.paid_at(),
                method: p.method(),
                amount: p.amount(),
            })
            .collect();

        let notes = order
            .map(|o| o.notes().to_owned())
            .unwrap_or_default();

        let (customer_name, customer_document, customer_phone) = match customer {
            Some(c) => (
                c.data().name.clone(),
                c.data().document.clone(),
                c.data().phone.clone().or_else(|| c.data().whatsapp.clone()),
            ),
            None => (WALK_IN_CUSTOMER_NAME.to_owned(), None, None),
        };

        uow.commit()?;

        Ok(ReceiptData {
            sale_id: sale.id(),
            sale_number: sale.number().to_owned(),
            issued_at: sale.created_at(),
            status: sale.status(),
            customer_name,
            customer_document,
            customer_phone,
            items,
            subtotal,
            order_discount: sale.order_discount(),
            total,
            payments: receipt_payments,
            total_paid,
            balance,
            amount_tendered,
            change_due,
            notes,
        })
    }
}

fn resolve_or_create_customer(
    uow: &mut dyn UnitOfWork,
    customer_id: Option<Uuid>,
    now: NaiveDateTime,
) -> Result<Customer, AppError> {
    if let Some(id) = customer_id {
        let customer = uow
            .find_customer(id)?
            .ok_or(AppError::NotFound("cliente"))?;
        if !customer.is_active() {
            return Err(DomainError::CustomerInactive.into());
        }
        return Ok(customer);
    }

    let filter = CustomerFilter {
        text: Some(WALK_IN_CUSTOMER_NAME.to_owned()),
        include_inactive: false,
    };
    if let Some(existing) = uow
        .search_customers(&filter)?
        .into_iter()
        .find(|c| c.data().name.eq_ignore_ascii_case(WALK_IN_CUSTOMER_NAME))
    {
        return Ok(existing);
    }

    let walk_in = Customer::create(
        Uuid::now_v7(),
        CustomerData {
            person_type: PersonType::Individual,
            name: WALK_IN_CUSTOMER_NAME.to_owned(),
            document: None,
            phone: Some("0000000000".to_owned()),
            whatsapp: None,
            address: None,
            notes: "Cliente avulso de balcão (PDV)".to_owned(),
        },
        now,
    )?;
    uow.insert_customer(&walk_in)?;
    Ok(walk_in)
}
