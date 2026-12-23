use chrono::NaiveDateTime;
use uuid::Uuid;

use super::contact::normalize_phone;
use super::customer::PersonType;
use super::document::TaxId;
use super::errors::DomainError;
use super::validation::required_text;

/// Regime tributário opcional para futura evolução fiscal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TaxRegime {
    #[default]
    Unspecified,
    Mei,
    SimplesNacional,
    LucroPresumido,
    LucroReal,
    Exempt,
}

impl TaxRegime {
    pub fn as_str(self) -> &'static str {
        match self {
            TaxRegime::Unspecified => "unspecified",
            TaxRegime::Mei => "mei",
            TaxRegime::SimplesNacional => "simples_nacional",
            TaxRegime::LucroPresumido => "lucro_presumido",
            TaxRegime::LucroReal => "lucro_real",
            TaxRegime::Exempt => "exempt",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "unspecified" => Some(TaxRegime::Unspecified),
            "mei" => Some(TaxRegime::Mei),
            "simples_nacional" => Some(TaxRegime::SimplesNacional),
            "lucro_presumido" => Some(TaxRegime::LucroPresumido),
            "lucro_real" => Some(TaxRegime::LucroReal),
            "exempt" => Some(TaxRegime::Exempt),
            _ => None,
        }
    }
}

/// Dados cadastrais do emitente (pessoa jurídica ou pessoa física).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuerData {
    pub person_type: PersonType,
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
    pub tax_regime: TaxRegime,
    pub main_cnae: String,
    pub certificate_path: Option<String>,
    pub nfce_csc_id: String,
    pub nfce_csc: String,
}

impl IssuerData {
    pub fn validated(self) -> Result<Self, DomainError> {
        let legal_name = required_text("razão social / nome completo", &self.legal_name)?;
        let raw_doc = required_text("CPF/CNPJ", &self.document)?;
        let tax_id = TaxId::parse(&raw_doc)?;
        if tax_id.kind() != self.person_type.expected_document() {
            return Err(DomainError::TaxIdKindMismatch);
        }

        let state = normalize_state(&self.state)?;
        let postal_code = normalize_postal_code(&self.postal_code)?;
        let phone = normalize_optional_phone(self.phone.as_deref())?;
        let whatsapp = normalize_optional_phone(self.whatsapp.as_deref())?;

        Ok(Self {
            person_type: self.person_type,
            legal_name,
            trade_name: self.trade_name.trim().to_owned(),
            document: tax_id.digits().to_owned(),
            state_registration: self.state_registration.trim().to_owned(),
            municipal_registration: self.municipal_registration.trim().to_owned(),
            street: self.street.trim().to_owned(),
            complement: self.complement.trim().to_owned(),
            neighborhood: self.neighborhood.trim().to_owned(),
            city: self.city.trim().to_owned(),
            state,
            postal_code,
            phone,
            whatsapp,
            email: self.email.trim().to_owned(),
            website: self.website.trim().to_owned(),
            logo_path: non_empty_owned(self.logo_path),
            contact_person: self.contact_person.trim().to_owned(),
            notes: self.notes.trim().to_owned(),
            tax_regime: self.tax_regime,
            main_cnae: self.main_cnae.trim().to_owned(),
            certificate_path: non_empty_owned(self.certificate_path),
            nfce_csc_id: self.nfce_csc_id.trim().to_owned(),
            nfce_csc: self.nfce_csc.trim().to_owned(),
        })
    }
}

fn non_empty_owned(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn normalize_optional_phone(raw: Option<&str>) -> Result<Option<String>, DomainError> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_phone)
        .transpose()
}

fn normalize_state(raw: &str) -> Result<String, DomainError> {
    let trimmed = raw.trim().to_uppercase();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.len() == 2 && trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
        Ok(trimmed)
    } else {
        Err(DomainError::InvalidStateCode)
    }
}

fn normalize_postal_code(raw: &str) -> Result<String, DomainError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '-' | '.' | ' '))
    {
        return Err(DomainError::InvalidPostalCode);
    }
    let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 8 {
        Ok(digits)
    } else {
        Err(DomainError::InvalidPostalCode)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issuer {
    id: Uuid,
    data: IssuerData,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

impl Issuer {
    pub fn create(id: Uuid, data: IssuerData, now: NaiveDateTime) -> Result<Self, DomainError> {
        Ok(Self {
            id,
            data: data.validated()?,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn restore(
        id: Uuid,
        data: IssuerData,
        created_at: NaiveDateTime,
        updated_at: NaiveDateTime,
    ) -> Self {
        Self { id, data, created_at, updated_at }
    }

    pub fn update(&mut self, data: IssuerData, now: NaiveDateTime) -> Result<(), DomainError> {
        self.data = data.validated()?;
        self.updated_at = now;
        Ok(())
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn data(&self) -> &IssuerData {
        &self.data
    }

    pub fn created_at(&self) -> NaiveDateTime {
        self.created_at
    }

    pub fn updated_at(&self) -> NaiveDateTime {
        self.updated_at
    }

    /// Nome de exibição em recibos e termos: prioriza Nome Fantasia quando preenchido.
    pub fn display_name(&self) -> &str {
        if self.data.trade_name.is_empty() {
            &self.data.legal_name
        } else {
            &self.data.trade_name
        }
    }

    /// Endereço formatado em uma linha para exibição em documentos.
    pub fn formatted_address(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.data.street.is_empty() {
            if self.data.complement.is_empty() {
                parts.push(self.data.street.clone());
            } else {
                parts.push(format!("{} ({})", self.data.street, self.data.complement));
            }
        }
        if !self.data.neighborhood.is_empty() {
            parts.push(self.data.neighborhood.clone());
        }
        let city_state = match (self.data.city.is_empty(), self.data.state.is_empty()) {
            (false, false) => Some(format!("{}/{}", self.data.city, self.data.state)),
            (false, true) => Some(self.data.city.clone()),
            (true, false) => Some(self.data.state.clone()),
            (true, true) => None,
        };
        if let Some(cs) = city_state {
            parts.push(cs);
        }
        if self.data.postal_code.len() == 8 {
            parts.push(format!(
                "CEP {}-{}",
                &self.data.postal_code[0..5],
                &self.data.postal_code[5..8]
            ));
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" — "))
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;

    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 23)
            .and_then(|d| d.and_hms_opt(11, 0, 0))
            .expect("data válida")
    }

    fn base_company() -> IssuerData {
        IssuerData {
            person_type: PersonType::Company,
            legal_name: "Empresa Exemplo Ltda".to_owned(),
            trade_name: "Exemplo Locações".to_owned(),
            document: "11.222.333/0001-81".to_owned(),
            state_registration: "Isento".to_owned(),
            municipal_registration: "12345".to_owned(),
            street: "Av. Paulista, 1000".to_owned(),
            complement: "Sala 12".to_owned(),
            neighborhood: "Bela Vista".to_owned(),
            city: "São Paulo".to_owned(),
            state: "sp".to_owned(),
            postal_code: "01310-100".to_owned(),
            phone: Some("(11) 3333-4444".to_owned()),
            whatsapp: Some("(11) 99999-8888".to_owned()),
            email: "contato@exemplo.com.br".to_owned(),
            website: "https://exemplo.com.br".to_owned(),
            logo_path: None,
            contact_person: "João Silva".to_owned(),
            notes: "Atendimento de seg a sáb".to_owned(),
            tax_regime: TaxRegime::SimplesNacional,
            main_cnae: "7739-0/03".to_owned(),
            certificate_path: None,
            nfce_csc_id: String::new(),
            nfce_csc: String::new(),
        }
    }

    #[test]
    fn creates_valid_company_and_individual_issuer() {
        let company = Issuer::create(Uuid::now_v7(), base_company(), now()).expect("empresa válida");
        assert_eq!(company.data().document, "11222333000181");
        assert_eq!(company.data().state, "SP");
        assert_eq!(company.data().postal_code, "01310100");
        assert_eq!(company.display_name(), "Exemplo Locações");

        let individual_data = IssuerData {
            person_type: PersonType::Individual,
            legal_name: "Maria Oliveira".to_owned(),
            trade_name: String::new(),
            document: "529.982.247-25".to_owned(),
            state_registration: String::new(),
            municipal_registration: String::new(),
            ..base_company()
        };
        let individual =
            Issuer::create(Uuid::now_v7(), individual_data, now()).expect("pessoa física válida");
        assert_eq!(individual.data().document, "52998224725");
        assert_eq!(individual.display_name(), "Maria Oliveira");
    }

    #[test]
    fn rejects_mismatched_tax_id_and_invalid_state_or_cep() {
        let mut wrong_doc = base_company();
        wrong_doc.document = "529.982.247-25".to_owned();
        assert_eq!(
            Issuer::create(Uuid::now_v7(), wrong_doc, now()),
            Err(DomainError::TaxIdKindMismatch)
        );

        let mut wrong_uf = base_company();
        wrong_uf.state = "SAO".to_owned();
        assert_eq!(
            Issuer::create(Uuid::now_v7(), wrong_uf, now()),
            Err(DomainError::InvalidStateCode)
        );

        let mut wrong_cep = base_company();
        wrong_cep.postal_code = "123".to_owned();
        assert_eq!(
            Issuer::create(Uuid::now_v7(), wrong_cep, now()),
            Err(DomainError::InvalidPostalCode)
        );
    }
}
