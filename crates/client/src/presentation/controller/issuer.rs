//! Tela de cadastro do Emitente (empresa ou pessoa física emissora de documentos).

use crate::application::issuer::IssuerService;
use crate::domain::customer::PersonType;
use crate::domain::issuer::{IssuerData, TaxRegime};

use super::{msg, non_empty, Controller};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssuerForm {
    /// 0 = Pessoa Jurídica (CNPJ), 1 = Pessoa Física (CPF)
    pub person_type_index: i32,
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
    pub phone: String,
    pub whatsapp: String,
    pub email: String,
    pub website: String,
    pub logo_path: String,
    pub contact_person: String,
    pub notes: String,
    /// 0=Não informado, 1=MEI, 2=Simples Nacional, 3=Lucro Presumido, 4=Lucro Real, 5=Isento
    pub tax_regime_index: i32,
    pub main_cnae: String,
    pub certificate_path: String,
    pub nfce_csc_id: String,
    pub nfce_csc: String,
}

fn tax_regime_from_index(index: i32) -> TaxRegime {
    match index {
        1 => TaxRegime::Mei,
        2 => TaxRegime::SimplesNacional,
        3 => TaxRegime::LucroPresumido,
        4 => TaxRegime::LucroReal,
        5 => TaxRegime::Exempt,
        _ => TaxRegime::Unspecified,
    }
}

fn tax_regime_to_index(regime: TaxRegime) -> i32 {
    match regime {
        TaxRegime::Unspecified => 0,
        TaxRegime::Mei => 1,
        TaxRegime::SimplesNacional => 2,
        TaxRegime::LucroPresumido => 3,
        TaxRegime::LucroReal => 4,
        TaxRegime::Exempt => 5,
    }
}

impl Controller {
    pub fn load_issuer_form(&mut self) -> Result<IssuerForm, String> {
        let issuer = IssuerService::new(&mut self.db, &self.clock)
            .get()
            .map_err(msg)?;

        let Some(issuer) = issuer else {
            return Ok(IssuerForm::default());
        };

        let d = issuer.data();
        Ok(IssuerForm {
            person_type_index: match d.person_type {
                PersonType::Company => 0,
                PersonType::Individual => 1,
            },
            legal_name: d.legal_name.clone(),
            trade_name: d.trade_name.clone(),
            document: d.document.clone(),
            state_registration: d.state_registration.clone(),
            municipal_registration: d.municipal_registration.clone(),
            street: d.street.clone(),
            complement: d.complement.clone(),
            neighborhood: d.neighborhood.clone(),
            city: d.city.clone(),
            state: d.state.clone(),
            postal_code: d.postal_code.clone(),
            phone: d.phone.clone().unwrap_or_default(),
            whatsapp: d.whatsapp.clone().unwrap_or_default(),
            email: d.email.clone(),
            website: d.website.clone(),
            logo_path: d.logo_path.clone().unwrap_or_default(),
            contact_person: d.contact_person.clone(),
            notes: d.notes.clone(),
            tax_regime_index: tax_regime_to_index(d.tax_regime),
            main_cnae: d.main_cnae.clone(),
            certificate_path: d.certificate_path.clone().unwrap_or_default(),
            nfce_csc_id: d.nfce_csc_id.clone(),
            nfce_csc: d.nfce_csc.clone(),
        })
    }

    pub fn save_issuer(&mut self, form: IssuerForm) -> Result<String, String> {
        let person_type = if form.person_type_index == 1 {
            PersonType::Individual
        } else {
            PersonType::Company
        };
        let data = IssuerData {
            person_type,
            legal_name: form.legal_name,
            trade_name: form.trade_name,
            document: form.document,
            state_registration: form.state_registration,
            municipal_registration: form.municipal_registration,
            street: form.street,
            complement: form.complement,
            neighborhood: form.neighborhood,
            city: form.city,
            state: form.state,
            postal_code: form.postal_code,
            phone: non_empty(&form.phone),
            whatsapp: non_empty(&form.whatsapp),
            email: form.email,
            website: form.website,
            logo_path: non_empty(&form.logo_path),
            contact_person: form.contact_person,
            notes: form.notes,
            tax_regime: tax_regime_from_index(form.tax_regime_index),
            main_cnae: form.main_cnae,
            certificate_path: non_empty(&form.certificate_path),
            nfce_csc_id: form.nfce_csc_id,
            nfce_csc: form.nfce_csc,
        };

        let issuer = IssuerService::new(&mut self.db, &self.clock)
            .save(data)
            .map_err(msg)?;

        Ok(format!(
            "Dados do emitente \"{}\" salvos com sucesso.",
            issuer.display_name()
        ))
    }
}
