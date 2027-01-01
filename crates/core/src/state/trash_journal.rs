use super::{State, StateResult};
use rusqlite::{TransactionBehavior, params};

pub(super) const SCHEMA: &str = "CREATE TABLE trash_journal (
    batch INTEGER NOT NULL,
    position INTEGER NOT NULL,
    file_key BLOB NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN
        ('queued', 'moving', 'moved', 'skipped', 'failed', 'cancelled', 'unknown')),
    PRIMARY KEY (batch, position)
);";

#[derive(Clone, Copy)]
pub struct TrashBatch(i64);

pub enum TrashOutcome {
    Moved,
    Skipped,
    Failed,
}

pub struct TrashRecovery {
    pub not_attempted: usize,
    pub unknown: usize,
}

impl State {
    pub fn begin_trash_batch<'a>(
        &mut self,
        keys: impl IntoIterator<Item = &'a [u8]>,
    ) -> StateResult<TrashBatch> {
        let mut keys = keys.into_iter().peekable();
        if keys.peek().is_none() {
            return Err("Select at least one file to move to Trash.".into());
        }
        let transaction = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let has_unfinished: bool = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM trash_journal WHERE outcome IN ('queued', 'moving'))",
            [],
            |row| row.get(0),
        )?;
        if has_unfinished {
            return Err("Reopen Unclutter to check the interrupted Trash operation first.".into());
        }
        let batch: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(batch), 0) + 1 FROM trash_journal",
            [],
            |row| row.get(0),
        )?;
        // Only the latest batch is needed for restart recovery.
        transaction.execute("DELETE FROM trash_journal", [])?;
        {
            let mut insert = transaction.prepare(
                "INSERT INTO trash_journal (batch, position, file_key, outcome)
                 VALUES (?1, ?2, ?3, 'queued')",
            )?;
            for (position, key) in keys.enumerate() {
                insert.execute(params![batch, position, key])?;
            }
        }
        transaction.commit()?;
        Ok(TrashBatch(batch))
    }

    pub fn start_trash_item(&self, batch: TrashBatch, position: usize) -> StateResult<()> {
        self.set_trash_outcome(batch, position, "queued", "moving")
    }

    pub fn finish_trash_item(
        &self,
        batch: TrashBatch,
        position: usize,
        outcome: TrashOutcome,
    ) -> StateResult<()> {
        let (previous, next) = match outcome {
            TrashOutcome::Moved => ("moving", "moved"),
            TrashOutcome::Skipped => ("queued", "skipped"),
            TrashOutcome::Failed => ("moving", "failed"),
        };
        self.set_trash_outcome(batch, position, previous, next)
    }

    fn set_trash_outcome(
        &self,
        batch: TrashBatch,
        position: usize,
        previous: &str,
        next: &str,
    ) -> StateResult<()> {
        let changed = self.db.execute(
            "UPDATE trash_journal SET outcome = ?4
             WHERE batch = ?1 AND position = ?2 AND outcome = ?3",
            params![batch.0, position, previous, next],
        )?;
        if changed != 1 {
            return Err(
                "The Trash journal changed unexpectedly. Refresh before trying again.".into(),
            );
        }
        Ok(())
    }

    pub fn cancel_queued_trash_items(&self, batch: TrashBatch) -> StateResult<()> {
        self.db.execute(
            "UPDATE trash_journal SET outcome = 'cancelled'
             WHERE batch = ?1 AND outcome = 'queued'",
            [batch.0],
        )?;
        Ok(())
    }

    /// Only call while holding the same operation lock used for OS Trash calls.
    pub fn recover_trash_journal(&mut self) -> StateResult<TrashRecovery> {
        let transaction = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let not_attempted = transaction.execute(
            "UPDATE trash_journal SET outcome = 'cancelled' WHERE outcome = 'queued'",
            [],
        )?;
        let unknown = transaction.execute(
            "UPDATE trash_journal SET outcome = 'unknown' WHERE outcome = 'moving'",
            [],
        )?;
        transaction.commit()?;
        Ok(TrashRecovery {
            not_attempted,
            unknown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn recovers_only_unfinished_items_and_refuses_duplicate_dispatch() {
        let mut state = State::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let keys = [
            b"confirmed".as_slice(),
            b"handed off",
            b"pending",
            b"skipped",
        ];
        let batch = state.begin_trash_batch(keys).unwrap();
        state.start_trash_item(batch, 0).unwrap();
        state
            .finish_trash_item(batch, 0, TrashOutcome::Moved)
            .unwrap();
        state
            .finish_trash_item(batch, 3, TrashOutcome::Skipped)
            .unwrap();
        state.start_trash_item(batch, 1).unwrap();
        assert!(state.start_trash_item(batch, 1).is_err());
        assert!(state.begin_trash_batch(keys).is_err());

        let recovered = state.recover_trash_journal().unwrap();
        assert_eq!((recovered.not_attempted, recovered.unknown), (1, 1));
        let mut query = state
            .db
            .prepare("SELECT outcome FROM trash_journal ORDER BY position")
            .unwrap();
        let outcomes: Vec<String> = query
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(outcomes, ["moved", "unknown", "cancelled", "skipped"]);
        drop(query);

        let recovered = state.recover_trash_journal().unwrap();
        assert_eq!((recovered.not_attempted, recovered.unknown), (0, 0));
        let next_batch = state.begin_trash_batch(keys).unwrap();
        assert!(state.start_trash_item(batch, 1).is_err());
        state.cancel_queued_trash_items(next_batch).unwrap();
        let recovered = state.recover_trash_journal().unwrap();
        assert_eq!((recovered.not_attempted, recovered.unknown), (0, 0));
    }
}
