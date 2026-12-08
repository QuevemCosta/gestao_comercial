use chrono::NaiveDateTime;
use uuid::Uuid;

use super::errors::DomainError;
use super::payment::PaymentMethod;
use super::validation::required_text;
use super::value_objects::Money;

/// Tipo de conta financeira.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountKind {
    Cash,
    Bank,
    Pix,
}

impl AccountKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AccountKind::Cash => "cash",
            AccountKind::Bank => "bank",
            AccountKind::Pix => "pix",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "cash" => Some(AccountKind::Cash),
            "bank" => Some(AccountKind::Bank),
            "pix" => Some(AccountKind::Pix),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AccountKind::Cash => "Caixa",
            AccountKind::Bank => "Banco",
            AccountKind::Pix => "PIX",
        }
    }

    /// Tipo de conta preferencial para um pagamento recebido.
    pub fn for_payment_method(method: PaymentMethod) -> Self {
        match method {
            PaymentMethod::Cash => AccountKind::Cash,
            PaymentMethod::Pix => AccountKind::Pix,
            PaymentMethod::CreditCard | PaymentMethod::DebitCard => AccountKind::Bank,
        }
    }
}

/// Dados editáveis de uma conta financeira. O saldo inicial é definido somente na criação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CashAccountData {
    pub name: String,
    pub kind: AccountKind,
    pub notes: String,
}

impl CashAccountData {
    pub fn validated(self) -> Result<Self, DomainError> {
        Ok(Self {
            name: required_text("nome da conta", &self.name)?,
            kind: self.kind,
            notes: self.notes.trim().to_owned(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CashAccount {
    id: Uuid,
    data: CashAccountData,
    initial_balance: Money,
    active: bool,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

impl CashAccount {
    pub fn create(
        id: Uuid,
        data: CashAccountData,
        initial_balance: Money,
        now: NaiveDateTime,
    ) -> Result<Self, DomainError> {
        if initial_balance.is_negative() {
            return Err(DomainError::NegativeValue("saldo inicial"));
        }
        Ok(Self {
            id,
            data: data.validated()?,
            initial_balance,
            active: true,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn restore(
        id: Uuid,
        data: CashAccountData,
        initial_balance: Money,
        active: bool,
        created_at: NaiveDateTime,
        updated_at: NaiveDateTime,
    ) -> Self {
        Self {
            id,
            data,
            initial_balance,
            active,
            created_at,
            updated_at,
        }
    }

    pub fn update(&mut self, data: CashAccountData, now: NaiveDateTime) -> Result<(), DomainError> {
        self.data = data.validated()?;
        self.updated_at = now;
        Ok(())
    }

    pub fn set_active(&mut self, active: bool, now: NaiveDateTime) {
        self.active = active;
        self.updated_at = now;
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn data(&self) -> &CashAccountData {
        &self.data
    }

    pub fn initial_balance(&self) -> Money {
        self.initial_balance
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn created_at(&self) -> NaiveDateTime {
        self.created_at
    }

    pub fn updated_at(&self) -> NaiveDateTime {
        self.updated_at
    }
}

/// Natureza da categoria financeira.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CashCategoryKind {
    Income,
    Expense,
}

impl CashCategoryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CashCategoryKind::Income => "income",
            CashCategoryKind::Expense => "expense",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "income" => Some(CashCategoryKind::Income),
            "expense" => Some(CashCategoryKind::Expense),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CashCategoryKind::Income => "Receita",
            CashCategoryKind::Expense => "Despesa",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CashCategory {
    id: Uuid,
    name: String,
    kind: CashCategoryKind,
    active: bool,
    created_at: NaiveDateTime,
}

impl CashCategory {
    pub fn create(
        id: Uuid,
        name: &str,
        kind: CashCategoryKind,
        created_at: NaiveDateTime,
    ) -> Result<Self, DomainError> {
        Ok(Self {
            id,
            name: required_text("nome da categoria financeira", name)?,
            kind,
            active: true,
            created_at,
        })
    }

    pub fn restore(
        id: Uuid,
        name: String,
        kind: CashCategoryKind,
        active: bool,
        created_at: NaiveDateTime,
    ) -> Self {
        Self {
            id,
            name,
            kind,
            active,
            created_at,
        }
    }

    pub fn rename(&mut self, name: &str) -> Result<(), DomainError> {
        self.name = required_text("nome da categoria financeira", name)?;
        Ok(())
    }

    pub fn set_active(&mut self, active: bool) {
        self.active = active;
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> CashCategoryKind {
        self.kind
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn created_at(&self) -> NaiveDateTime {
        self.created_at
    }
}

/// Tipo da movimentação de caixa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CashMovementKind {
    Income,
    Expense,
    Transfer,
}

impl CashMovementKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CashMovementKind::Income => "income",
            CashMovementKind::Expense => "expense",
            CashMovementKind::Transfer => "transfer",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "income" => Some(CashMovementKind::Income),
            "expense" => Some(CashMovementKind::Expense),
            "transfer" => Some(CashMovementKind::Transfer),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CashMovementKind::Income => "Entrada",
            CashMovementKind::Expense => "Saída",
            CashMovementKind::Transfer => "Transferência",
        }
    }
}

/// Direção do impacto no saldo da conta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CashDirection {
    In,
    Out,
}

impl CashDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            CashDirection::In => "in",
            CashDirection::Out => "out",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "in" => Some(CashDirection::In),
            "out" => Some(CashDirection::Out),
            _ => None,
        }
    }
}

/// Origem do lançamento no fluxo de caixa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CashOrigin {
    Manual,
    SalePayment(Uuid),
    RentalPayment(Uuid),
}

impl CashOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            CashOrigin::Manual => "manual",
            CashOrigin::SalePayment(_) => "sale_payment",
            CashOrigin::RentalPayment(_) => "rental_payment",
        }
    }

    pub fn origin_id(self) -> Option<Uuid> {
        match self {
            CashOrigin::Manual => None,
            CashOrigin::SalePayment(id) | CashOrigin::RentalPayment(id) => Some(id),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CashOrigin::Manual => "Manual",
            CashOrigin::SalePayment(_) => "Pagamento de venda",
            CashOrigin::RentalPayment(_) => "Pagamento de locação",
        }
    }

    pub fn parse(raw: &str, origin_id: Option<Uuid>) -> Option<Self> {
        match (raw, origin_id) {
            ("manual", None) => Some(CashOrigin::Manual),
            ("sale_payment", Some(id)) => Some(CashOrigin::SalePayment(id)),
            ("rental_payment", Some(id)) => Some(CashOrigin::RentalPayment(id)),
            _ => None,
        }
    }
}

/// Lançamento de fluxo de caixa. Imutável após gravado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CashMovement {
    id: Uuid,
    account_id: Uuid,
    category_id: Option<Uuid>,
    kind: CashMovementKind,
    direction: CashDirection,
    amount: Money,
    occurred_at: NaiveDateTime,
    description: String,
    origin: CashOrigin,
    transfer_group_id: Option<Uuid>,
}

impl CashMovement {
    pub fn income(
        id: Uuid,
        account_id: Uuid,
        category_id: Uuid,
        amount: Money,
        occurred_at: NaiveDateTime,
        description: &str,
        origin: CashOrigin,
    ) -> Result<Self, DomainError> {
        ensure_positive(amount)?;
        Ok(Self {
            id,
            account_id,
            category_id: Some(category_id),
            kind: CashMovementKind::Income,
            direction: CashDirection::In,
            amount,
            occurred_at,
            description: required_text("descrição", description)?,
            origin,
            transfer_group_id: None,
        })
    }

    pub fn expense(
        id: Uuid,
        account_id: Uuid,
        category_id: Uuid,
        amount: Money,
        occurred_at: NaiveDateTime,
        description: &str,
    ) -> Result<Self, DomainError> {
        ensure_positive(amount)?;
        Ok(Self {
            id,
            account_id,
            category_id: Some(category_id),
            kind: CashMovementKind::Expense,
            direction: CashDirection::Out,
            amount,
            occurred_at,
            description: required_text("descrição", description)?,
            origin: CashOrigin::Manual,
            transfer_group_id: None,
        })
    }

    /// Cria os dois movimentos vinculados de uma transferência: saída na origem e entrada no destino.
    #[allow(clippy::too_many_arguments)]
    pub fn transfer_pair(
        out_id: Uuid,
        in_id: Uuid,
        transfer_group_id: Uuid,
        from_account_id: Uuid,
        to_account_id: Uuid,
        amount: Money,
        occurred_at: NaiveDateTime,
        description: &str,
    ) -> Result<(Self, Self), DomainError> {
        if from_account_id == to_account_id {
            return Err(DomainError::SameTransferAccount);
        }
        ensure_positive(amount)?;
        let description = required_text("descrição", description)?;

        let outgoing = Self {
            id: out_id,
            account_id: from_account_id,
            category_id: None,
            kind: CashMovementKind::Transfer,
            direction: CashDirection::Out,
            amount,
            occurred_at,
            description: description.clone(),
            origin: CashOrigin::Manual,
            transfer_group_id: Some(transfer_group_id),
        };
        let incoming = Self {
            id: in_id,
            account_id: to_account_id,
            category_id: None,
            kind: CashMovementKind::Transfer,
            direction: CashDirection::In,
            amount,
            occurred_at,
            description,
            origin: CashOrigin::Manual,
            transfer_group_id: Some(transfer_group_id),
        };
        Ok((outgoing, incoming))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn restore(
        id: Uuid,
        account_id: Uuid,
        category_id: Option<Uuid>,
        kind: CashMovementKind,
        direction: CashDirection,
        amount: Money,
        occurred_at: NaiveDateTime,
        description: String,
        origin: CashOrigin,
        transfer_group_id: Option<Uuid>,
    ) -> Self {
        Self {
            id,
            account_id,
            category_id,
            kind,
            direction,
            amount,
            occurred_at,
            description,
            origin,
            transfer_group_id,
        }
    }

    /// Valor com sinal segundo a direção na conta: positivo para entrada, negativo para saída.
    pub fn signed_amount(&self) -> Result<Money, DomainError> {
        match self.direction {
            CashDirection::In => Ok(self.amount),
            CashDirection::Out => Money::ZERO.checked_sub(self.amount),
        }
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn account_id(&self) -> Uuid {
        self.account_id
    }

    pub fn category_id(&self) -> Option<Uuid> {
        self.category_id
    }

    pub fn kind(&self) -> CashMovementKind {
        self.kind
    }

    pub fn direction(&self) -> CashDirection {
        self.direction
    }

    pub fn amount(&self) -> Money {
        self.amount
    }

    pub fn occurred_at(&self) -> NaiveDateTime {
        self.occurred_at
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn origin(&self) -> CashOrigin {
        self.origin
    }

    pub fn transfer_group_id(&self) -> Option<Uuid> {
        self.transfer_group_id
    }
}

fn ensure_positive(amount: Money) -> Result<(), DomainError> {
    if amount <= Money::ZERO {
        Err(DomainError::NonPositiveCashAmount)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 11, 20)
            .and_then(|date| date.and_hms_opt(10, 0, 0))
            .expect("data de teste válida")
    }

    #[test]
    fn account_rejects_negative_initial_balance() {
        let data = CashAccountData {
            name: "Caixa".to_owned(),
            kind: AccountKind::Cash,
            notes: String::new(),
        };
        let err = CashAccount::create(Uuid::now_v7(), data, Money::from_cents(-1), now())
            .unwrap_err();
        assert_eq!(err, DomainError::NegativeValue("saldo inicial"));
    }

    #[test]
    fn movement_requires_positive_amount_and_description() {
        let acc = Uuid::now_v7();
        let cat = Uuid::now_v7();
        assert_eq!(
            CashMovement::income(
                Uuid::now_v7(),
                acc,
                cat,
                Money::ZERO,
                now(),
                "venda",
                CashOrigin::Manual,
            ),
            Err(DomainError::NonPositiveCashAmount)
        );
        assert_eq!(
            CashMovement::expense(Uuid::now_v7(), acc, cat, Money::from_cents(100), now(), "   "),
            Err(DomainError::EmptyField("descrição"))
        );
    }

    #[test]
    fn transfer_rejects_same_account_and_links_both_legs() -> Result<(), DomainError> {
        let same = Uuid::now_v7();
        let err = CashMovement::transfer_pair(
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            same,
            same,
            Money::from_cents(500),
            now(),
            "repasse",
        )
        .unwrap_err();
        assert_eq!(err, DomainError::SameTransferAccount);

        let group = Uuid::now_v7();
        let from = Uuid::now_v7();
        let to = Uuid::now_v7();
        let (out_mov, in_mov) = CashMovement::transfer_pair(
            Uuid::now_v7(),
            Uuid::now_v7(),
            group,
            from,
            to,
            Money::from_cents(1500),
            now(),
            "depósito bancário",
        )?;

        assert_eq!(out_mov.direction(), CashDirection::Out);
        assert_eq!(out_mov.signed_amount()?, Money::from_cents(-1500));
        assert_eq!(in_mov.direction(), CashDirection::In);
        assert_eq!(in_mov.signed_amount()?, Money::from_cents(1500));
        assert_eq!(out_mov.transfer_group_id(), Some(group));
        assert_eq!(in_mov.transfer_group_id(), Some(group));
        assert_eq!(out_mov.category_id(), None);
        assert_eq!(in_mov.category_id(), None);
        Ok(())
    }

    #[test]
    fn payment_methods_map_to_expected_account_kinds() {
        assert_eq!(AccountKind::for_payment_method(PaymentMethod::Cash), AccountKind::Cash);
        assert_eq!(AccountKind::for_payment_method(PaymentMethod::Pix), AccountKind::Pix);
        assert_eq!(AccountKind::for_payment_method(PaymentMethod::CreditCard), AccountKind::Bank);
        assert_eq!(AccountKind::for_payment_method(PaymentMethod::DebitCard), AccountKind::Bank);
    }
}
