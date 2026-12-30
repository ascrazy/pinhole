//! What people can spend on paid AI requests. Amounts are in millionths of a dollar.
//!
//! An estimate is set aside before each request, and corrected to the real cost afterwards. All of it
//! is kept by OpenStreetMap's number of whoever caused it, and apart from everything else. So deleting
//! a photo, a ticket or an account gives nothing back.

use sqlx::SqliteConnection;

use super::users;
use crate::budget::{Budget, Use};

/// What came of asking for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reserved {
    /// It can start. Once it is over, pass this number to [`settle`].
    Yes(i64),
    /// Not now, but perhaps once the other requests of the same mapper are over.
    Later,
    UsedUp,
}

/// Someone's budget at this moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Balance {
    /// Everything they ever got.
    pub total: i64,
    pub spent: i64,
    /// For requests that run right now.
    reserved: i64,
    /// How many photos were read and still need their place.
    searches: i64,
}

impl Balance {
    /// What a new request can use. Reading leaves enough to find the places of the photos before it.
    fn free(&self, budget: &Budget, kind: Use) -> i64 {
        let left = self.total - self.spent - self.reserved;
        match kind {
            Use::ReadPhoto => left - self.searches * budget.estimate(Use::FindPlace),
            Use::FindPlace => left,
        }
    }

    pub fn is_used_up(&self, budget: &Budget) -> bool {
        // Requests that run may turn out to be cheaper, so the rest only waits.
        let when_done = Self {
            reserved: 0,
            ..*self
        };
        when_done.photos_left(budget) == 0
    }

    /// About how many more photos can be read, with their places. None can start at zero.
    pub fn photos_left(&self, budget: &Budget) -> u32 {
        budget.photos(self.free(budget, Use::ReadPhoto))
    }
}

pub async fn balance(
    db: &mut SqliteConnection,
    osm_id: i64,
    budget: &Budget,
) -> sqlx::Result<Balance> {
    let searches = sqlx::query_scalar!(
        r#"SELECT count(*) AS "searches!: i64" FROM jobs j JOIN tickets t ON t.id = j.ticket_id
         JOIN walks w ON w.id = t.walk_id JOIN users u ON u.id = w.user_id
         WHERE u.osm_id = ?1 AND j.kind = 'find_place' AND j.status IN ('queued', 'running')"#,
        osm_id
    )
    .fetch_one(&mut *db)
    .await?;
    balance_with(db, osm_id, budget, searches).await
}

/// The same, if so many photos were read and still need their place.
pub async fn balance_with(
    db: &mut SqliteConnection,
    osm_id: i64,
    budget: &Budget,
    searches: i64,
) -> sqlx::Result<Balance> {
    let row = sqlx::query!(
        r#"SELECT coalesce((SELECT extra FROM ai_budgets WHERE osm_id = ?1), 0) AS "extra!: i64",
                  coalesce((SELECT spent FROM ai_budgets WHERE osm_id = ?1), 0) AS "spent!: i64",
                  coalesce((SELECT sum(amount) FROM ai_reservations WHERE osm_id = ?1), 0)
                      AS "reserved!: i64""#,
        osm_id
    )
    .fetch_one(db)
    .await?;
    Ok(Balance {
        total: budget.per_user + row.extra,
        spent: row.spent,
        reserved: row.reserved,
        searches,
    })
}

/// Sets the estimate for a request aside, for the owner of a job. Call it in a write, right before
/// the request, so that requests at the same time cannot use the same money.
pub async fn reserve(
    db: &mut SqliteConnection,
    job_id: &str,
    budget: &Budget,
    kind: Use,
    now: i64,
) -> sqlx::Result<Reserved> {
    let Some(osm_id) = users::osm_id_of_job(db, job_id).await? else {
        return Ok(Reserved::UsedUp);
    };
    let balance = balance(db, osm_id, budget).await?;
    reserve_from(db, osm_id, &balance, budget, kind, now).await
}

/// The same for anyone whose balance is known. Get that in the same write.
pub async fn reserve_from(
    db: &mut SqliteConnection,
    osm_id: i64,
    balance: &Balance,
    budget: &Budget,
    kind: Use,
    now: i64,
) -> sqlx::Result<Reserved> {
    let (free, amount) = (balance.free(budget, kind), budget.to_reserve(kind));
    if free < amount {
        return Ok(if free + balance.reserved < amount {
            Reserved::UsedUp
        } else {
            Reserved::Later
        });
    }
    sqlx::query!(
        "INSERT INTO ai_budgets (osm_id) VALUES (?1) ON CONFLICT DO NOTHING",
        osm_id
    )
    .execute(&mut *db)
    .await?;
    let id = sqlx::query_scalar!(
        r#"INSERT INTO ai_reservations (osm_id, amount, at) VALUES (?1, ?2, ?3)
           RETURNING id AS "id!""#,
        osm_id,
        amount,
        now
    )
    .fetch_one(db)
    .await?;
    Ok(Reserved::Yes(id))
}

/// Replaces a reservation with the real cost.
pub async fn settle(db: &mut SqliteConnection, id: i64, cost: i64) -> sqlx::Result<()> {
    let osm_id = sqlx::query_scalar!(
        "DELETE FROM ai_reservations WHERE id = ?1 RETURNING osm_id",
        id
    )
    .fetch_optional(&mut *db)
    .await?;
    // Otherwise, it was charged as lost already.
    if let Some(osm_id) = osm_id {
        sqlx::query!(
            "UPDATE ai_budgets SET spent = spent + ?2 WHERE osm_id = ?1",
            osm_id,
            cost
        )
        .execute(db)
        .await?;
    }
    Ok(())
}

/// Charges reservations from before this time in full. Nobody waits for their answers any more, but
/// they may have cost money.
pub async fn charge_lost(db: &mut SqliteConnection, before: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE ai_budgets SET spent = spent + lost.amount
         FROM (SELECT osm_id, sum(amount) AS amount FROM ai_reservations WHERE at < ?1
               GROUP BY osm_id) AS lost
         WHERE lost.osm_id = ai_budgets.osm_id",
        before
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!("DELETE FROM ai_reservations WHERE at < ?1", before)
        .execute(db)
        .await?;
    Ok(())
}

/// Adds to what someone can spend.
pub async fn give(db: &mut SqliteConnection, osm_id: i64, amount: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO ai_budgets (osm_id, extra) VALUES (?1, ?2)
         ON CONFLICT (osm_id) DO UPDATE SET extra = extra + excluded.extra",
        osm_id,
        amount
    )
    .execute(db)
    .await?;
    Ok(())
}
