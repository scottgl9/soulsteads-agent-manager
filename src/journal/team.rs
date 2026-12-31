use super::{Intent, Journal};
use crate::identity::Binding;
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};

impl Journal {
    pub(crate) fn enable_teams(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS team_activity (
            ticket TEXT PRIMARY KEY REFERENCES activity(ticket), audience TEXT NOT NULL,
            team TEXT NOT NULL, scope TEXT NOT NULL, policy TEXT NOT NULL,
            actor TEXT NOT NULL, binding TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS team_scope ON team_activity(audience,team,scope,policy);",
        )?;
        Ok(())
    }

    pub(crate) fn begin_team(
        &mut self,
        i: &Intent,
        audience: &str,
        binding: &Binding,
    ) -> Result<bool> {
        self.reconcile_failed()?;
        let tx = self.db.unchecked_transaction()?;
        if !self.begin(i)? {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO team_activity(ticket,audience,team,scope,policy,actor,binding)
            VALUES(?,?,?,?,?,?,?)",
            params![
                i.ticket.to_string(),
                audience,
                binding.team,
                binding.scope,
                binding.policy,
                binding.account,
                binding.id
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn team_history(&self, audience: &str, binding: &Binding) -> Result<Vec<Value>> {
        self.reconcile_failed()?;
        let mut stmt=self.db.prepare("SELECT time,actor,action,outcome FROM team_activity t
            JOIN activity a ON t.ticket=a.ticket WHERE audience=? AND team=? AND scope=? AND policy=?
            ORDER BY a.rowid DESC LIMIT 100")?;
        let rows = stmt.query_map(
            params![audience, binding.team, binding.scope, binding.policy],
            |r| {
                Ok(json!({
                    "time":r.get::<_,i64>(0)?,"actor":r.get::<_,String>(1)?,
                    "action":r.get::<_,String>(2)?,"outcome":r.get::<_,String>(3)?
                }))
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
