use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use uuid::Uuid;

use crate::application::error::AppError;
use crate::application::unit_of_work::{Transactor, UnitOfWork};
use crate::domain::text::search_key;

use super::error::StorageError;
use super::migrations;

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_READER_POOL_SIZE: usize = 6;

/// Conexão com o banco SQLite local. Único ponto que abre conexões.
pub struct Database {
    conn: Connection,
    active_actor: Option<Uuid>,
}

impl Database {
    /// Abre (ou cria) um banco em arquivo, usando WAL para leituras durante escritas.
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::finish_setup(conn)
    }

    /// Banco em memória, usado nos testes.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::finish_setup(Connection::open_in_memory()?)
    }

    fn finish_setup(mut conn: Connection) -> Result<Self, StorageError> {
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(BUSY_TIMEOUT)?;

        let foreign_keys: i64 = conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0))?;
        if foreign_keys != 1 {
            return Err(StorageError::ForeignKeysDisabled);
        }

        register_functions(&conn)?;
        migrations::apply(&mut conn)?;
        Ok(Self {
            conn,
            active_actor: None,
        })
    }

    /// Executa `f` com o `user_id` ativo associado à conexão (para preencher `created_by` em inserções).
    pub fn with_actor<T, F>(&mut self, actor: Option<Uuid>, f: F) -> T
    where
        F: FnOnce(&mut Self) -> T,
    {
        let previous = self.active_actor;
        self.active_actor = actor;
        let result = f(self);
        self.active_actor = previous;
        result
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn schema_version(&self) -> Result<i64, StorageError> {
        migrations::current_version(&self.conn)
    }
}

/// Conexão SQLite somente leitura (`SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON`).
/// Usada pelo pool de leitores no servidor para consultas concorrentes em modo WAL.
pub struct ReadDatabase {
    conn: Connection,
}

impl ReadDatabase {
    pub fn open_readonly(path: &Path) -> Result<Self, StorageError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)?;
        conn.pragma_update(None, "query_only", true)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        register_functions(&conn)?;
        Ok(Self { conn })
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }
}

impl Transactor for ReadDatabase {
    fn begin(&mut self) -> Result<Box<dyn UnitOfWork + '_>, AppError> {
        Err(AppError::Storage(
            "operação de escrita não permitida em conexão somente leitura".to_owned(),
        ))
    }

    fn begin_read(&mut self) -> Result<Box<dyn UnitOfWork + '_>, AppError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(to_app_error)?;
        let unit: Box<dyn UnitOfWork + '_> = Box::new(SqliteUnitOfWork { tx, actor: None });
        Ok(unit)
    }
}

/// Pool assimétrico SQLite para o servidor multi-usuário:
/// - **1 conexão exclusiva de escrita** (`BEGIN IMMEDIATE`), serializando gravações em memória sem `SQLITE_BUSY`;
/// - **N conexões somente leitura** em paralelo sobre o modo WAL.
#[derive(Clone)]
pub struct SqlitePool {
    path: PathBuf,
    writer: Arc<Mutex<Database>>,
    readers: Arc<Vec<Mutex<ReadDatabase>>>,
    next_reader: Arc<AtomicUsize>,
}

impl SqlitePool {
    /// Abre o banco (aplicando migrations na conexão de escrita) e cria o pool de leitores.
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        Self::open_with_readers(path, DEFAULT_READER_POOL_SIZE)
    }

    pub fn open_with_readers(path: &Path, reader_count: usize) -> Result<Self, StorageError> {
        let writer = Database::open(path)?;
        let count = reader_count.max(1);
        let mut readers = Vec::with_capacity(count);
        for _ in 0..count {
            readers.push(Mutex::new(ReadDatabase::open_readonly(path)?));
        }
        Ok(Self {
            path: path.to_path_buf(),
            writer: Arc::new(Mutex::new(writer)),
            readers: Arc::new(readers),
            next_reader: Arc::new(AtomicUsize::new(0)),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Executa uma operação de escrita de forma serializada no único writer do servidor.
    pub fn write<T, F>(&self, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&mut Database) -> Result<T, AppError>,
    {
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| AppError::Storage("lock de escrita do banco foi envenenado".to_owned()))?;
        f(&mut guard)
    }

    /// Executa uma operação de escrita serializada associando o `user_id` autenticado à conexão
    /// para rastreabilidade automática em `created_by`.
    pub fn write_as<T, F>(&self, actor_id: Uuid, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&mut Database) -> Result<T, AppError>,
    {
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| AppError::Storage("lock de escrita do banco foi envenenado".to_owned()))?;
        guard.with_actor(Some(actor_id), f)
    }

    /// Executa uma consulta em uma das conexões somente leitura do pool (sem bloquear escritas).
    pub fn read<T, F>(&self, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&mut ReadDatabase) -> Result<T, AppError>,
    {
        let idx = self.next_reader.fetch_add(1, Ordering::Relaxed) % self.readers.len();
        let mut guard = self.readers[idx]
            .lock()
            .map_err(|_| AppError::Storage("lock de leitura do banco foi envenenado".to_owned()))?;
        f(&mut guard)
    }
}

/// Funções SQL próprias da aplicação.
/// `search_key(texto)` permite buscas sem diferenciar acentos nem maiúsculas.
fn register_functions(conn: &Connection) -> Result<(), StorageError> {
    conn.create_scalar_function(
        "search_key",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let text: Option<String> = ctx.get(0)?;
            Ok(text.map(|value| search_key(&value)))
        },
    )?;
    Ok(())
}

/// Unidade de trabalho sobre uma transação SQLite.
/// Ao ser descartada sem `commit`, a transação é desfeita automaticamente.
pub struct SqliteUnitOfWork<'a> {
    tx: Transaction<'a>,
    actor: Option<Uuid>,
}

impl SqliteUnitOfWork<'_> {
    pub(crate) fn conn(&self) -> &Connection {
        &self.tx
    }

    pub(crate) fn actor_id_string(&self) -> Option<String> {
        self.actor.map(|id| id.to_string())
    }
}

impl UnitOfWork for SqliteUnitOfWork<'_> {
    fn commit(self: Box<Self>) -> Result<(), AppError> {
        let unit = *self;
        unit.tx.commit().map_err(to_app_error)
    }
}

impl Transactor for Database {
    fn begin(&mut self) -> Result<Box<dyn UnitOfWork + '_>, AppError> {
        let actor = self.active_actor;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(to_app_error)?;
        let unit: Box<dyn UnitOfWork + '_> = Box::new(SqliteUnitOfWork { tx, actor });
        Ok(unit)
    }

    fn begin_read(&mut self) -> Result<Box<dyn UnitOfWork + '_>, AppError> {
        let actor = self.active_actor;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(to_app_error)?;
        let unit: Box<dyn UnitOfWork + '_> = Box::new(SqliteUnitOfWork { tx, actor });
        Ok(unit)
    }
}

fn to_app_error(err: rusqlite::Error) -> AppError {
    AppError::Storage(err.to_string())
}
