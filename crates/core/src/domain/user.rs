use chrono::NaiveDateTime;
use gestao_comercial_protocol::Role;
use uuid::Uuid;

use super::errors::DomainError;
use super::validation::required_text;

/// Identidade do usuário autenticado que executa uma operação no servidor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub user_id: Uuid,
    pub username: String,
    pub role: Role,
}

impl Actor {
    pub fn has_role(&self, required: Role) -> bool {
        self.role.satisfies(required)
    }
}

/// Usuário cadastrado no sistema multi-usuário.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    id: Uuid,
    username: String,
    full_name: String,
    role: Role,
    active: bool,
    version: i64,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

impl User {
    pub fn create(
        id: Uuid,
        username: &str,
        full_name: &str,
        role: Role,
        now: NaiveDateTime,
    ) -> Result<Self, DomainError> {
        let username = required_text("usuário", username)?.to_lowercase();
        if username.chars().any(char::is_whitespace) {
            return Err(DomainError::InvalidUsername);
        }
        let full_name = required_text("nome completo", full_name)?;
        Ok(Self {
            id,
            username,
            full_name,
            role,
            active: true,
            version: 1,
            created_at: now,
            updated_at: now,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn restore(
        id: Uuid,
        username: String,
        full_name: String,
        role: Role,
        active: bool,
        version: i64,
        created_at: NaiveDateTime,
        updated_at: NaiveDateTime,
    ) -> Self {
        Self {
            id,
            username,
            full_name,
            role,
            active,
            version,
            created_at,
            updated_at,
        }
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    pub fn full_name(&self) -> &str {
        &self.full_name
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn version(&self) -> i64 {
        self.version
    }

    pub fn created_at(&self) -> NaiveDateTime {
        self.created_at
    }

    pub fn updated_at(&self) -> NaiveDateTime {
        self.updated_at
    }
}
