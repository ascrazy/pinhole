//! Accounts: users, invitations, sessions and sign-ins on their way. Secrets are only stored as
//! hashes, or encrypted.

use sqlx::SqliteConnection;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: String,
    pub osm_id: i64,
    pub name: String,
    /// Whether their OpenStreetMap token still works, as far as we know.
    pub can_send: bool,
    /// Whether the app may use their own ChatGPT plan.
    pub may_use_chatgpt: bool,
}

/// Invites someone by the name on their OpenStreetMap profile. False if they were invited before.
pub async fn invite(db: &mut SqliteConnection, name: &str, now: i64) -> sqlx::Result<bool> {
    let added = sqlx::query!(
        "INSERT INTO invites (name, invited_at) VALUES (?1, ?2) ON CONFLICT (name) DO NOTHING",
        name,
        now
    )
    .execute(db)
    .await?;
    Ok(added.rows_affected() == 1)
}

/// Takes an invitation back and signs them out everywhere. Their data stays. False if there was
/// no such invitation.
pub async fn uninvite(db: &mut SqliteConnection, name: &str) -> sqlx::Result<bool> {
    sqlx::query!(
        "DELETE FROM sessions WHERE user_id IN (
             SELECT u.id FROM users u JOIN invites i ON i.osm_id = u.osm_id WHERE i.name = ?1)",
        name
    )
    .execute(&mut *db)
    .await?;
    let removed = sqlx::query!("DELETE FROM invites WHERE name = ?1", name)
        .execute(db)
        .await?;
    Ok(removed.rows_affected() == 1)
}

pub struct Invite {
    pub name: String,
    /// OpenStreetMap's number for them, if they have signed in.
    pub osm_id: Option<i64>,
    pub may_use_chatgpt: bool,
}

/// Everyone who is invited.
pub async fn invites(db: &mut SqliteConnection) -> sqlx::Result<Vec<Invite>> {
    sqlx::query_as!(
        Invite,
        r#"SELECT name, osm_id, chatgpt AS "may_use_chatgpt: bool" FROM invites ORDER BY name"#
    )
    .fetch_all(db)
    .await
}

/// Decides whether the app may use someone's own ChatGPT plan. False if they are not invited.
pub async fn allow_chatgpt(
    db: &mut SqliteConnection,
    name: &str,
    is_allowed: bool,
) -> sqlx::Result<bool> {
    let changed = sqlx::query!(
        "UPDATE invites SET chatgpt = ?2 WHERE name = ?1",
        name,
        is_allowed
    )
    .execute(db)
    .await?;
    Ok(changed.rows_affected() == 1)
}

/// OpenStreetMap's number for someone who has signed in. Their present name counts before the one they
/// were invited by, which may be somebody else's now.
pub async fn osm_id_of(db: &mut SqliteConnection, name: &str) -> sqlx::Result<Option<i64>> {
    let known = sqlx::query_scalar!(
        "SELECT osm_id FROM users WHERE name = ?1 COLLATE NOCASE ORDER BY signed_in_at DESC LIMIT 1",
        name
    )
    .fetch_optional(&mut *db)
    .await?;
    if known.is_some() {
        return Ok(known);
    }
    let invited = sqlx::query_scalar!("SELECT osm_id FROM invites WHERE name = ?1", name)
        .fetch_optional(db)
        .await?;
    Ok(invited.flatten())
}

/// Whether this account may come in. The first sign-in ties an invitation to the account, because
/// anyone could take over a name that its owner gave up.
pub async fn use_invite(db: &mut SqliteConnection, osm_id: i64, name: &str) -> sqlx::Result<bool> {
    let known = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM invites WHERE osm_id = ?1) AS "known: bool""#,
        osm_id
    )
    .fetch_one(&mut *db)
    .await?;
    if known {
        return Ok(true);
    }
    let tied = sqlx::query!(
        "UPDATE invites SET osm_id = ?1 WHERE name = ?2 AND osm_id IS NULL",
        osm_id,
        name
    )
    .execute(db)
    .await?;
    Ok(tied.rows_affected() == 1)
}

/// The ID of an account, which is created with `id` if it is new.
pub async fn put(
    db: &mut SqliteConnection,
    id: &str,
    osm_id: i64,
    name: &str,
    now: i64,
) -> sqlx::Result<String> {
    sqlx::query_scalar!("INSERT INTO users (id, osm_id, name, created_at, signed_in_at)
         VALUES (?1, ?2, ?3, ?4, ?4)
         ON CONFLICT (osm_id) DO UPDATE SET name = excluded.name, signed_in_at = excluded.signed_in_at
         RETURNING id", id, osm_id, name, now)
    .fetch_one(db)
    .await
}

pub async fn get(db: &mut SqliteConnection, id: &str) -> sqlx::Result<Option<User>> {
    sqlx::query_as!(
        User,
        r#"SELECT id, osm_id, name, osm_token IS NOT NULL AS "can_send: bool",
                  EXISTS (SELECT 1 FROM invites i WHERE i.osm_id = users.osm_id AND i.chatgpt)
                      AS "may_use_chatgpt: bool"
           FROM users WHERE id = ?1"#,
        id
    )
    .fetch_optional(db)
    .await
}

pub async fn by_name(db: &mut SqliteConnection, name: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar!("SELECT id FROM users WHERE name = ?1", name)
        .fetch_optional(db)
        .await
}

/// Stores a new token, and lets everything that waited for it go on.
pub async fn set_token(db: &mut SqliteConnection, id: &str, sealed: &[u8]) -> sqlx::Result<()> {
    sqlx::query!("UPDATE users SET osm_token = ?2 WHERE id = ?1", id, sealed)
        .execute(&mut *db)
        .await?;
    sqlx::query!(
        "UPDATE tickets SET send_problem = NULL WHERE state = 'ready'
           AND walk_id IN (SELECT id FROM walks WHERE user_id = ?1)",
        id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Forgets a token that does not work, unless there is a newer one.
pub async fn drop_token(db: &mut SqliteConnection, id: &str, sealed: &[u8]) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE users SET osm_token = NULL WHERE id = ?1 AND osm_token = ?2",
        id,
        sealed
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn token(db: &mut SqliteConnection, id: &str) -> sqlx::Result<Option<Vec<u8>>> {
    let token = sqlx::query_scalar!("SELECT osm_token FROM users WHERE id = ?1", id)
        .fetch_optional(db)
        .await?;
    Ok(token.flatten())
}

/// Whether what the owner of a walk is done with can be sent.
pub async fn owner_can_send(db: &mut SqliteConnection, walk_id: &str) -> sqlx::Result<bool> {
    let can = sqlx::query_scalar!(
        r#"SELECT u.osm_token IS NOT NULL AS "can_send: bool"
         FROM walks w JOIN users u ON u.id = w.user_id
         WHERE w.id = ?1"#,
        walk_id
    )
    .fetch_optional(db)
    .await?;
    Ok(can.unwrap_or(false))
}

/// The number that OpenStreetMap knows a ticket's mapper by.
pub async fn osm_id_of_ticket(
    db: &mut SqliteConnection,
    ticket_id: &str,
) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT u.osm_id FROM tickets t JOIN walks w ON w.id = t.walk_id
         JOIN users u ON u.id = w.user_id WHERE t.id = ?1",
        ticket_id
    )
    .fetch_optional(db)
    .await
}

/// The same for a job.
pub async fn osm_id_of_job(db: &mut SqliteConnection, job_id: &str) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT u.osm_id FROM jobs j JOIN tickets t ON t.id = j.ticket_id
         JOIN walks w ON w.id = t.walk_id JOIN users u ON u.id = w.user_id WHERE j.id = ?1",
        job_id
    )
    .fetch_optional(db)
    .await
}

/// Gives someone the walks from before there were accounts.
pub async fn claim_walks(db: &mut SqliteConnection, id: &str) -> sqlx::Result<u64> {
    let walks = sqlx::query!("UPDATE walks SET user_id = ?1 WHERE user_id IS NULL", id)
        .execute(db)
        .await?;
    Ok(walks.rows_affected())
}

pub async fn add_session(
    db: &mut SqliteConnection,
    token_sha256: &str,
    user_id: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO sessions (token_sha256, user_id, created_at, used_at) VALUES (?1, ?2, ?3, ?3)",
        token_sha256,
        user_id,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Whose session this is and when it was last used, if they are still invited.
pub async fn of_session(
    db: &mut SqliteConnection,
    token_sha256: &str,
    used_since: i64,
) -> sqlx::Result<Option<(String, i64)>> {
    sqlx::query!(
        "SELECT s.user_id, s.used_at FROM sessions s
         JOIN users u ON u.id = s.user_id JOIN invites i ON i.osm_id = u.osm_id
         WHERE s.token_sha256 = ?1 AND s.used_at >= ?2",
        token_sha256,
        used_since
    )
    .map(|row| (row.user_id, row.used_at))
    .fetch_optional(db)
    .await
}

pub async fn touch_session(
    db: &mut SqliteConnection,
    token_sha256: &str,
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE sessions SET used_at = ?2 WHERE token_sha256 = ?1",
        token_sha256,
        now
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn end_session(db: &mut SqliteConnection, token_sha256: &str) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM sessions WHERE token_sha256 = ?1", token_sha256)
        .execute(db)
        .await?;
    Ok(())
}

/// Removes what is too old, and all but the newest sign-ins that are still on their way.
pub async fn tidy(
    db: &mut SqliteConnection,
    now: i64,
    used_since: i64,
    most_logins: u32,
) -> sqlx::Result<()> {
    sqlx::query!("DELETE FROM logins WHERE expires_at < ?1", now)
        .execute(&mut *db)
        .await?;
    sqlx::query!("DELETE FROM login_codes WHERE expires_at < ?1", now)
        .execute(&mut *db)
        .await?;
    sqlx::query!("DELETE FROM sessions WHERE used_at < ?1", used_since)
        .execute(&mut *db)
        .await?;
    sqlx::query!(
        "DELETE FROM logins WHERE rowid IN (
             SELECT rowid FROM logins ORDER BY rowid DESC LIMIT -1 OFFSET ?1)",
        most_logins
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn add_login(
    db: &mut SqliteConnection,
    state_sha256: &str,
    challenge: &str,
    verifier: &str,
    expires_at: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO logins (state_sha256, challenge, verifier, expires_at)
         VALUES (?1, ?2, ?3, ?4)",
        state_sha256,
        challenge,
        verifier,
        expires_at
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The app's challenge and our verifier. Works once.
pub async fn take_login(
    db: &mut SqliteConnection,
    state_sha256: &str,
    now: i64,
) -> sqlx::Result<Option<(String, String)>> {
    let login = sqlx::query!(
        "DELETE FROM logins WHERE state_sha256 = ?1 RETURNING challenge, verifier, expires_at",
        state_sha256
    )
    .fetch_optional(db)
    .await?;
    Ok(login
        .filter(|login| login.expires_at >= now)
        .map(|login| (login.challenge, login.verifier)))
}

pub async fn add_code(
    db: &mut SqliteConnection,
    code_sha256: &str,
    challenge: &str,
    user_id: &str,
    expires_at: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO login_codes (code_sha256, challenge, user_id, expires_at)
         VALUES (?1, ?2, ?3, ?4)",
        code_sha256,
        challenge,
        user_id,
        expires_at
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The app's challenge and the user. Works once.
pub async fn take_code(
    db: &mut SqliteConnection,
    code_sha256: &str,
    now: i64,
) -> sqlx::Result<Option<(String, String)>> {
    let code = sqlx::query!(
        "DELETE FROM login_codes WHERE code_sha256 = ?1 RETURNING challenge, user_id, expires_at",
        code_sha256
    )
    .fetch_optional(db)
    .await?;
    Ok(code
        .filter(|code| code.expires_at >= now)
        .map(|code| (code.challenge, code.user_id)))
}

/// What belongs to someone, and is not for anyone else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thing {
    Walk,
    Ticket,
    Photo,
}

pub async fn owns(
    db: &mut SqliteConnection,
    user_id: &str,
    thing: Thing,
    id: &str,
) -> sqlx::Result<bool> {
    let query = match thing {
        Thing::Walk => sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM walks WHERE id = ?2 AND user_id = ?1) AS "owns: bool""#,
            user_id,
            id
        ),
        Thing::Ticket => sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM tickets t JOIN walks w ON w.id = t.walk_id
                              WHERE t.id = ?2 AND w.user_id = ?1) AS "owns: bool""#,
            user_id,
            id
        ),
        // The same picture is stored once. Whoever added it has a ticket with it.
        Thing::Photo => sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM ticket_photos tp JOIN tickets t ON t.id = tp.ticket_id
                              JOIN walks w ON w.id = t.walk_id
                              WHERE tp.photo_id = ?2 AND w.user_id = ?1) AS "owns: bool""#,
            user_id,
            id
        ),
    };
    query.fetch_one(db).await
}

/// Whether something of theirs may be on its way to the map at this moment.
pub async fn is_sending(db: &mut SqliteConnection, id: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM changesets c JOIN sends s ON s.changeset_id = c.id
                        JOIN approvals a ON a.id = s.approval_id AND a.withdrawn_at IS NULL
                        JOIN tickets t ON t.id = a.ticket_id AND t.state = 'ready'
                        JOIN walks w ON w.id = t.walk_id
                        WHERE w.user_id = ?1 AND c.status IN ('open', 'uploading'))
                AS "sending: bool""#,
        id
    )
    .fetch_one(db)
    .await
}

/// Deletes an account with everything in it. What is on the map stays there.
pub async fn delete(db: &mut SqliteConnection, id: &str) -> sqlx::Result<()> {
    let photos = sqlx::query_scalar!(
        "SELECT DISTINCT tp.photo_id FROM ticket_photos tp JOIN tickets t ON t.id = tp.ticket_id
         JOIN walks w ON w.id = t.walk_id WHERE w.user_id = ?1",
        id
    )
    .fetch_all(&mut *db)
    .await?;
    sqlx::query!(
        "DELETE FROM results WHERE approval_id IN (
             SELECT a.id FROM approvals a JOIN tickets t ON t.id = a.ticket_id
             JOIN walks w ON w.id = t.walk_id WHERE w.user_id = ?1)",
        id
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "DELETE FROM sends WHERE approval_id IN (
             SELECT a.id FROM approvals a JOIN tickets t ON t.id = a.ticket_id
             JOIN walks w ON w.id = t.walk_id WHERE w.user_id = ?1)",
        id
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "DELETE FROM approvals WHERE id IN (
             SELECT a.id FROM approvals a JOIN tickets t ON t.id = a.ticket_id
             JOIN walks w ON w.id = t.walk_id WHERE w.user_id = ?1)",
        id
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "DELETE FROM changesets WHERE walk_id IN (SELECT id FROM walks WHERE user_id = ?1)",
        id
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!(
        "DELETE FROM tickets WHERE walk_id IN (SELECT id FROM walks WHERE user_id = ?1)",
        id
    )
    .execute(&mut *db)
    .await?;
    sqlx::query!("DELETE FROM walks WHERE user_id = ?1", id)
        .execute(&mut *db)
        .await?;
    sqlx::query!("DELETE FROM users WHERE id = ?1", id)
        .execute(&mut *db)
        .await?;
    super::photos::delete_unused(db, &photos).await
}
