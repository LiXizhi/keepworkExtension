//! OCR collection and read-only presentation share a database, not a grant.
//! Loading the collection still requires a fresh, verified native window.
use super::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::de::DeserializeOwned;

fn disk(_: impl std::fmt::Display) -> PersonaError {
    PersonaError::bad("无法读写本机微信收件箱，请检查存储空间和目录权限")
}

fn decode<T: DeserializeOwned>(s: &str) -> Result<T, PersonaError> {
    serde_json::from_str(s).map_err(disk)
}

fn encode<T: Serialize>(v: &T) -> Result<String, PersonaError> {
    serde_json::to_string(v).map_err(disk)
}

pub(in super::super) struct Store(Connection);

impl Store {
    pub(in super::super) fn connection(&self) -> &Connection {
        &self.0
    }

    pub(in super::super) fn transaction<T>(
        &self,
        update: impl FnOnce(&Connection) -> Result<T, PersonaError>,
    ) -> Result<T, PersonaError> {
        let tx = self.0.unchecked_transaction().map_err(disk)?;
        let value = update(&tx)?;
        tx.commit().map_err(disk)?;
        Ok(value)
    }

    pub(in super::super) fn open(dir: &Path) -> Result<Self, PersonaError> {
        std::fs::create_dir_all(dir).map_err(disk)?;
        let db = Connection::open(dir.join(FILE)).map_err(disk)?;
        db.execute_batch("PRAGMA secure_delete = ON;
            CREATE TABLE IF NOT EXISTS auth (only_row INTEGER PRIMARY KEY CHECK(only_row=1), grant_json TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS directory (scope TEXT PRIMARY KEY, data TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS history (scope TEXT NOT NULL, chat TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY(scope,chat));
            CREATE TABLE IF NOT EXISTS receipt (scope TEXT NOT NULL, request TEXT NOT NULL, fingerprint TEXT NOT NULL, result TEXT NOT NULL, PRIMARY KEY(scope,request));")
            .map_err(disk)?;
        local::init(&db)?;
        Ok(Self(db))
    }

    pub(super) fn grant(&self) -> Result<Option<Grant>, PersonaError> {
        self.0
            .query_row("SELECT grant_json FROM auth", [], |r| r.get::<_, String>(0))
            .optional()
            .map_err(disk)?
            .as_deref()
            .map(decode)
            .transpose()
    }

    pub(super) fn authorize(&self, grant: &Grant) -> Result<(), PersonaError> {
        self.0
            .execute("INSERT OR REPLACE INTO auth VALUES(1,?1)", [encode(grant)?])
            .map_err(disk)?;
        Ok(())
    }

    pub(super) fn revoke(&self) -> Result<(), PersonaError> {
        self.0.execute("DELETE FROM auth", []).map_err(disk)?;
        Ok(())
    }

    pub(super) fn read_directory(&self, scope: &str) -> Result<Roster, PersonaError> {
        Ok(self
            .0
            .query_row("SELECT data FROM directory WHERE scope=?1", [scope], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(disk)?
            .as_deref()
            .map(decode)
            .transpose()?
            .unwrap_or_default())
    }

    pub(super) fn history(&self, scope: &str, key: &str) -> Result<History, PersonaError> {
        Ok(self.saved_history(scope, key)?.unwrap_or_default())
    }

    pub(super) fn saved_history(
        &self,
        scope: &str,
        key: &str,
    ) -> Result<Option<History>, PersonaError> {
        self.0
            .query_row(
                "SELECT data FROM history WHERE scope=?1 AND chat=?2",
                [scope, key],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(disk)?
            .as_deref()
            .map(decode)
            .transpose()
    }

    // Publish the new sidebar, reminder state and bubbles together. A crash
    // must not leave cleared text accessible via the old preview or vice versa.
    pub(super) fn save<T>(
        &self,
        scope: &str,
        roster: &Roster,
        updates: &[(String, History)],
        publish: impl FnOnce(&Connection, &str) -> Result<T, PersonaError>,
    ) -> Result<T, PersonaError> {
        self.transaction(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO directory VALUES(?1,?2)",
                params![scope, encode(roster)?],
            )
            .map_err(disk)?;
            for (key, history) in updates {
                tx.execute(
                    "INSERT OR REPLACE INTO history VALUES(?1,?2,?3)",
                    params![scope, key, encode(history)?],
                )
                .map_err(disk)?;
            }
            publish(tx, scope)
        })
    }

    // Reserve before crossing the process boundary. Even a timeout, a dropped
    // HTTP request or a helper crash can no longer produce a second click.
    pub(super) fn reserve(
        &self,
        scope: &str,
        request: &str,
        fingerprint: &str,
    ) -> Result<Option<Value>, PersonaError> {
        let inserted = self
            .0
            .execute(
                "INSERT OR IGNORE INTO receipt VALUES(?1,?2,?3,?4)",
                params![scope, request, fingerprint, encode(&unknown())?],
            )
            .map_err(disk)?;
        if inserted == 1 {
            return Ok(None);
        }
        let (old, data): (String, String) = self
            .0
            .query_row(
                "SELECT fingerprint,result FROM receipt WHERE scope=?1 AND request=?2",
                [scope, request],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(disk)?;
        if old != fingerprint {
            return Err(PersonaError::bad("此发送标识已用于其它内容，未发送"));
        }
        decode(&data).map(Some)
    }

    pub(super) fn finish(
        &self,
        scope: &str,
        request: &str,
        receipt: &Value,
    ) -> Result<(), PersonaError> {
        self.0
            .execute(
                "UPDATE receipt SET result=?3 WHERE scope=?1 AND request=?2",
                params![scope, request, encode(receipt)?],
            )
            .map_err(disk)?;
        Ok(())
    }
}
