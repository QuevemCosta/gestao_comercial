use rusqlite::{params, OptionalExtension, Row};

use crate::domain::customer::PersonType;
use crate::domain::errors::RepositoryError;
use crate::domain::issuer::{Issuer, IssuerData, TaxRegime};
use crate::domain::repositories::IssuerRepository;

use super::database::SqliteUnitOfWork;
use super::sqlite_helpers::{format_dt, invalid_value, map_error, parse_dt, parse_uuid};

impl IssuerRepository for SqliteUnitOfWork<'_> {
    fn load_issuer(&self) -> Result<Option<Issuer>, RepositoryError> {
        let sql = "SELECT id, person_type, legal_name, trade_name, document,
                          state_registration, municipal_registration,
                          street, complement, neighborhood, city, state, postal_code,
                          phone, whatsapp, email, website, logo_path, contact_person, notes,
                          tax_regime, main_cnae, certificate_path, nfce_csc_id, nfce_csc,
                          created_at, updated_at
                   FROM issuer
                   LIMIT 1";
        self.conn()
            .query_row(sql, [], row_to_issuer)
            .optional()
            .map_err(map_error)
    }

    fn save_issuer(&mut self, issuer: &Issuer) -> Result<(), RepositoryError> {
        let d = issuer.data();
        self.conn()
            .execute(
                "INSERT INTO issuer (
                    id, person_type, legal_name, trade_name, document,
                    state_registration, municipal_registration,
                    street, complement, neighborhood, city, state, postal_code,
                    phone, whatsapp, email, website, logo_path, contact_person, notes,
                    tax_regime, main_cnae, certificate_path, nfce_csc_id, nfce_csc,
                    version, created_at, updated_at
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5,
                    ?6, ?7,
                    ?8, ?9, ?10, ?11, ?12, ?13,
                    ?14, ?15, ?16, ?17, ?18, ?19, ?20,
                    ?21, ?22, ?23, ?24, ?25,
                    1, ?26, ?27
                 )
                 ON CONFLICT(id) DO UPDATE SET
                    person_type = excluded.person_type,
                    legal_name = excluded.legal_name,
                    trade_name = excluded.trade_name,
                    document = excluded.document,
                    state_registration = excluded.state_registration,
                    municipal_registration = excluded.municipal_registration,
                    street = excluded.street,
                    complement = excluded.complement,
                    neighborhood = excluded.neighborhood,
                    city = excluded.city,
                    state = excluded.state,
                    postal_code = excluded.postal_code,
                    phone = excluded.phone,
                    whatsapp = excluded.whatsapp,
                    email = excluded.email,
                    website = excluded.website,
                    logo_path = excluded.logo_path,
                    contact_person = excluded.contact_person,
                    notes = excluded.notes,
                    tax_regime = excluded.tax_regime,
                    main_cnae = excluded.main_cnae,
                    certificate_path = excluded.certificate_path,
                    nfce_csc_id = excluded.nfce_csc_id,
                    nfce_csc = excluded.nfce_csc,
                    version = issuer.version + 1,
                    updated_at = excluded.updated_at",
                params![
                    issuer.id().to_string(),
                    d.person_type.as_str(),
                    d.legal_name,
                    d.trade_name,
                    d.document,
                    d.state_registration,
                    d.municipal_registration,
                    d.street,
                    d.complement,
                    d.neighborhood,
                    d.city,
                    d.state,
                    d.postal_code,
                    d.phone,
                    d.whatsapp,
                    d.email,
                    d.website,
                    d.logo_path,
                    d.contact_person,
                    d.notes,
                    d.tax_regime.as_str(),
                    d.main_cnae,
                    d.certificate_path,
                    d.nfce_csc_id,
                    d.nfce_csc,
                    format_dt(issuer.created_at()),
                    format_dt(issuer.updated_at()),
                ],
            )
            .map_err(map_error)?;
        Ok(())
    }
}

fn row_to_issuer(row: &Row<'_>) -> rusqlite::Result<Issuer> {
    let id_raw: String = row.get(0)?;
    let person_raw: String = row.get(1)?;
    let tax_regime_raw: String = row.get(20)?;
    let created_raw: String = row.get(25)?;
    let updated_raw: String = row.get(26)?;

    let person_type =
        PersonType::parse(&person_raw).ok_or_else(|| invalid_value("person_type", &person_raw))?;
    let tax_regime = TaxRegime::parse(&tax_regime_raw)
        .ok_or_else(|| invalid_value("tax_regime", &tax_regime_raw))?;

    Ok(Issuer::restore(
        parse_uuid(&id_raw)?,
        IssuerData {
            person_type,
            legal_name: row.get(2)?,
            trade_name: row.get(3)?,
            document: row.get(4)?,
            state_registration: row.get(5)?,
            municipal_registration: row.get(6)?,
            street: row.get(7)?,
            complement: row.get(8)?,
            neighborhood: row.get(9)?,
            city: row.get(10)?,
            state: row.get(11)?,
            postal_code: row.get(12)?,
            phone: row.get(13)?,
            whatsapp: row.get(14)?,
            email: row.get(15)?,
            website: row.get(16)?,
            logo_path: row.get(17)?,
            contact_person: row.get(18)?,
            notes: row.get(19)?,
            tax_regime,
            main_cnae: row.get(21)?,
            certificate_path: row.get(22)?,
            nfce_csc_id: row.get(23)?,
            nfce_csc: row.get(24)?,
        },
        parse_dt(&created_raw)?,
        parse_dt(&updated_raw)?,
    ))
}
