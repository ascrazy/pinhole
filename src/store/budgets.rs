//! What people can spend on paid AI requests. Amounts are in millionths of a dollar.
//!
//! An estimate is set aside before each request, and corrected to the real cost afterwards. All of it
//! is kept for the phone that caused it, also after Pinhole AI was turned off there. So that gives nothing back.
//!
//! All phones together also have a limit for each day, in case somebody finds a way to be many phones.

use sqlx::SqliteConnection;

use crate::budget::{Budget, Use};

/// What came of asking for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reserved {
    /// It can start. Once it is over, pass this number to [`settle`].
    Yes(i64),
    /// Not now, but perhaps once the other requests of the same phone are over.
    Later,
    UsedUp,
    /// All phones together have spent what they may today.
    NotToday,
}

/// A phone's budget at this moment.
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

/// If so many photos were read and still need their place.
pub async fn balance(
    db: &mut SqliteConnection,
    device_id: i64,
    budget: &Budget,
    searches: i64,
) -> sqlx::Result<Balance> {
    let row = sqlx::query!(
        r#"SELECT coalesce((SELECT extra FROM devices WHERE id = ?1), 0) AS "extra!: i64",
                  coalesce((SELECT spent FROM devices WHERE id = ?1), 0) AS "spent!: i64",
                  coalesce((SELECT sum(amount) FROM ai_reservations WHERE device_id = ?1), 0)
                      AS "reserved!: i64""#,
        device_id
    )
    .fetch_one(db)
    .await?;
    Ok(Balance {
        total: budget.per_device + row.extra,
        spent: row.spent,
        reserved: row.reserved,
        searches,
    })
}

/// Sets the estimate for a request aside. Get the balance in the same write, right before the request, so
/// that requests at the same time cannot use the same money.
pub async fn reserve(
    db: &mut SqliteConnection,
    device_id: i64,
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
    if today(db, now).await? + amount > budget.per_day {
        return Ok(Reserved::NotToday);
    }
    let id = sqlx::query_scalar!(
        r#"INSERT INTO ai_reservations (device_id, amount, at) VALUES (?1, ?2, ?3)
           RETURNING id AS "id!""#,
        device_id,
        amount,
        now
    )
    .fetch_one(db)
    .await?;
    Ok(Reserved::Yes(id))
}

const DAY: i64 = 24 * 60 * 60 * 1000;

/// What all phones have spent since midnight in UTC, with what runs right now.
async fn today(db: &mut SqliteConnection, now: i64) -> sqlx::Result<i64> {
    let day = now / DAY;
    sqlx::query_scalar!(
        r#"SELECT coalesce((SELECT spent FROM ai_days WHERE day = ?1), 0)
                + coalesce((SELECT sum(amount) FROM ai_reservations), 0) AS "spent!: i64""#,
        day
    )
    .fetch_one(db)
    .await
}

/// Writes down what a request has cost.
async fn charge(
    db: &mut SqliteConnection,
    device_id: i64,
    cost: i64,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE devices SET spent = spent + ?2 WHERE id = ?1",
        device_id,
        cost
    )
    .execute(&mut *db)
    .await?;
    let day = now / DAY;
    sqlx::query!(
        "INSERT INTO ai_days (day, spent) VALUES (?1, ?2)
         ON CONFLICT (day) DO UPDATE SET spent = spent + excluded.spent",
        day,
        cost
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Replaces a reservation with the real cost.
pub async fn settle(db: &mut SqliteConnection, id: i64, cost: i64, now: i64) -> sqlx::Result<()> {
    let device_id = sqlx::query_scalar!(
        "DELETE FROM ai_reservations WHERE id = ?1 RETURNING device_id",
        id
    )
    .fetch_optional(&mut *db)
    .await?;
    // Otherwise, it was charged as lost already.
    match device_id {
        Some(device_id) => charge(db, device_id, cost, now).await,
        None => Ok(()),
    }
}

/// Charges reservations from before this time in full. Nobody waits for their answers any more, but
/// they may have cost money.
pub async fn charge_lost(db: &mut SqliteConnection, before: i64) -> sqlx::Result<()> {
    let lost = sqlx::query!(
        "DELETE FROM ai_reservations WHERE at < ?1 RETURNING device_id, amount, at",
        before
    )
    .fetch_all(&mut *db)
    .await?;
    for row in lost {
        charge(db, row.device_id, row.amount, row.at).await?;
    }
    Ok(())
}

/// Adds to what a phone can spend.
pub async fn give(db: &mut SqliteConnection, device_id: i64, amount: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE devices SET extra = extra + ?2 WHERE id = ?1",
        device_id,
        amount
    )
    .execute(db)
    .await?;
    Ok(())
}
