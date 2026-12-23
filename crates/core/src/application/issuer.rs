use uuid::Uuid;

use crate::domain::issuer::{Issuer, IssuerData};

use super::clock::Clock;
use super::error::AppError;
use super::unit_of_work::Transactor;

/// Casos de uso do cadastro do emitente (empresa ou pessoa física).
pub struct IssuerService<'a, S> {
    store: &'a mut S,
    clock: &'a dyn Clock,
}

impl<'a, S> IssuerService<'a, S> {
    pub fn new(store: &'a mut S, clock: &'a dyn Clock) -> Self {
        Self { store, clock }
    }
}

impl<S: Transactor> IssuerService<'_, S> {
    pub fn get(&mut self) -> Result<Option<Issuer>, AppError> {
        let uow = self.store.begin_read()?;
        let issuer = uow.load_issuer()?;
        uow.commit()?;
        Ok(issuer)
    }

    pub fn save(&mut self, data: IssuerData) -> Result<Issuer, AppError> {
        let now = self.clock.now();
        let mut uow = self.store.begin()?;
        let issuer = match uow.load_issuer()? {
            Some(mut existing) => {
                existing.update(data, now)?;
                existing
            }
            None => Issuer::create(Uuid::now_v7(), data, now)?,
        };
        uow.save_issuer(&issuer)?;
        uow.commit()?;
        Ok(issuer)
    }
}
