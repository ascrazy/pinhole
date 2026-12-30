//! Finishes what phones handed over before they sent their edits themselves, and writes down how that goes. How an
//! edit is sent is in [`pinhole_core::send`], which phones use as well. What cannot be sent from here any more goes
//! back to its phone. See docs/publishing.md.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use pinhole_api::TicketState;
pub use pinhole_core::send::{Outcome, SendError};
use pinhole_core::{
    edit::RETURNED,
    send::{Journal, REJECTED, Sender, Unfinished, Unsaved, signature},
};
use serde_json::json;
use tokio::{sync::Notify, time::sleep};

use crate::{
    accounts::Accounts,
    app::{new_id, now},
    osm::{Client, Object, Osm, Uploaded},
    places::Point,
    remote::RemoteError,
    store::{
        Store, Tx, edits, places,
        sending::{self, Approved},
        tickets::{self, Actor},
        users,
    },
};

/// How long to wait after the first failure.
pub const PAUSE: Duration = Duration::from_secs(15);
const LONGEST_PAUSE: Duration = Duration::from_secs(10 * 60);

fn unsaved(error: impl ToString) -> Unsaved {
    Unsaved(error.to_string())
}

/// Sends whatever is done, one place after the other, each in the name of its owner.
pub struct Courier {
    pub store: Arc<Store>,
    pub accounts: Arc<Accounts>,
    pub site: String,
    /// Signalled when something may have changed. Otherwise, it only looks now and then.
    pub wake: Arc<Notify>,
    pub pause: Duration,
}

impl Courier {
    /// Runs until it is dropped. Dropping it in the middle is safe.
    pub async fn run(self) {
        let mut pause = self.pause;
        loop {
            let wait = match self.send_all().await {
                Ok(()) => {
                    pause = self.pause;
                    LONGEST_PAUSE
                }
                Err(error) => {
                    let wait = pause.max(error.wait().unwrap_or_default());
                    pause = (pause * 2).min(LONGEST_PAUSE);
                    wait
                }
            };
            tokio::select! {
                () = self.wake.notified() => {}
                () = sleep(wait) => {}
            }
        }
    }

    async fn waiting(&self) -> sqlx::Result<Vec<(String, String)>> {
        sending::waiting(&mut *self.store.read().await?).await
    }

    /// Goes on with the next user if one has trouble, and returns the last trouble.
    async fn send_all(&self) -> Result<(), SendError> {
        let waiting = self.waiting().await.map_err(unsaved)?;
        let mut users: Vec<(String, VecDeque<String>)> = Vec::new();
        for (user_id, ticket_id) in waiting {
            match users.iter_mut().find(|(known, _)| *known == user_id) {
                Some((_, tickets)) => tickets.push_back(ticket_id),
                None => users.push((user_id, VecDeque::from([ticket_id]))),
            }
        }
        let mut result = Ok(());
        for (user_id, tickets) in users {
            if let Err(error) = self.send_of(&user_id, tickets).await {
                result = Err(error);
            }
        }
        let stranded = self.stranded().await.map_err(unsaved)?;
        for ticket_id in stranded {
            if let Err(error) = self.give_back(&ticket_id).await {
                tracing::warn!(
                    ticket = ticket_id,
                    code = error.code(),
                    detail = error.detail(),
                    "a place cannot go back to its phone yet"
                );
                result = Err(error);
            }
        }
        result
    }

    async fn stranded(&self) -> sqlx::Result<Vec<String>> {
        sending::stranded(&mut *self.store.read().await?).await
    }

    /// Lets the phone send a ticket that cannot be sent from here any more, once it is certain that nothing of it
    /// has arrived, and that nothing still can.
    async fn give_back(&self, ticket_id: &str) -> Result<(), SendError> {
        let Some(work) = Work::load(&self.store, ticket_id).await.map_err(unsaved)? else {
            return Ok(());
        };
        let client = Client::new().map_err(RemoteError::unavailable)?;
        // What has become of an upload, everyone may read.
        let osm = Osm::new(&self.site, "", client);
        if let Some(before) = &work.before
            && work.sender(&osm).look_up(before).await?
        {
            return Ok(());
        }
        let write = async {
            let mut tx = self.store.write().await?;
            come_back(&mut tx, ticket_id, RETURNED, None).await?;
            tx.commit().await
        };
        write.await.map_err(|error| unsaved(error).into())
    }

    /// Stops at the first problem that the user's other places would have as well.
    async fn send_of(&self, user_id: &str, mut left: VecDeque<String>) -> Result<(), SendError> {
        let token = self.accounts.token(user_id).await.map_err(unsaved)?;
        let Some((token, sealed)) = token else {
            return Ok(());
        };
        let client = Client::new().map_err(RemoteError::unavailable)?;
        let osm = Osm::new(&self.site, &token, client);
        while let Some(ticket_id) = left.pop_front() {
            let Err(error) = send(&self.store, &osm, &ticket_id).await else {
                continue;
            };
            tracing::warn!(
                ticket = ticket_id,
                code = error.code(),
                detail = error.detail(),
                "a place was not sent"
            );
            let written = self.write_trouble(&ticket_id, &error, &left).await;
            written.map_err(unsaved)?;
            if error.is_final() {
                continue;
            }
            if error.code() == "not_allowed" {
                // Only the mapper can change that, by signing in again.
                let forgotten = self.accounts.refused(user_id, &sealed).await;
                return forgotten.map_err(|error| unsaved(error).into());
            }
            return Err(error);
        }
        Ok(())
    }

    /// Writes down why a ticket was not sent, also for the others of the same mapper that wait for that.
    async fn write_trouble(
        &self,
        ticket_id: &str,
        error: &SendError,
        others: &VecDeque<String>,
    ) -> sqlx::Result<()> {
        let mut tx = self.store.write().await?;
        if error.is_final() {
            // It would wait forever, and nothing of it is on the map.
            come_back(&mut tx, ticket_id, REJECTED, None).await?;
            return tx.commit().await;
        }
        tickets::set_send_problem(&mut tx, ticket_id, Some(error.code())).await?;
        let code = match error {
            SendError::Uncertain(_) => "unavailable",
            _ => error.code(),
        };
        for ticket_id in others {
            tickets::set_send_problem(&mut tx, ticket_id, Some(code)).await?;
        }
        tx.commit().await
    }
}

/// Ends an approval, because `why`. Its phone hears of it, and makes a new edit. Until then, everything
/// about the ticket stays as it is.
async fn come_back(
    tx: &mut Tx,
    ticket_id: &str,
    why: &'static str,
    object: Option<&Object>,
) -> sqlx::Result<()> {
    let time = now();
    let element = match object {
        Some(object) => Some(object.element(position(tx, ticket_id).await?)),
        None => None,
    };
    sending::end(tx, ticket_id, Some(why), element.as_ref(), time).await?;
    edits::withdraw(tx, ticket_id, time).await?;
    tickets::set_send_problem(tx, ticket_id, Some(why)).await?;
    tickets::set_state(tx, ticket_id, TicketState::NeedsReview, time).await?;
    let detail = json!({ "why": why });
    tickets::add_event(tx, ticket_id, Actor::Worker, "came_back", &detail, time).await
}

/// Where the mapper saw the place. OpenStreetMap does not say where an outline is.
async fn position(tx: &mut Tx, ticket_id: &str) -> sqlx::Result<Point> {
    let snapshot = places::snapshot_of_ticket(tx, ticket_id).await?;
    if let Some(position) = snapshot.and_then(|snapshot| snapshot.location) {
        return Ok(position);
    }
    let ticket = tickets::get(tx, ticket_id).await?;
    Ok(ticket
        .and_then(|ticket| ticket.location)
        .unwrap_or_default())
}

/// A ticket that is ready.
struct Work<'a> {
    book: Book<'a>,
    /// Its last upload, if nobody knows yet how it ended.
    before: Option<Unfinished<String>>,
    mapper: i64,
    made_with: String,
}

impl<'a> Work<'a> {
    async fn load(store: &'a Store, ticket_id: &str) -> sqlx::Result<Option<Self>> {
        let mut tx = store.read().await?;
        let approved = sending::ready(&mut tx, ticket_id).await?;
        let before = sending::unfinished(&mut tx, ticket_id).await?;
        let mapper = users::osm_id_of_ticket(&mut tx, ticket_id).await?;
        Ok(approved.zip(mapper).map(|(approved, mapper)| Self {
            book: Book { store, approved },
            before: before.map(|before| Unfinished {
                upload: before.id,
                changeset: before.osm_id,
            }),
            mapper,
            made_with: signature(crate::VERSION),
        }))
    }

    fn sender<'b>(&'b self, osm: &'b Osm<Client>) -> Sender<'b, Client, Book<'a>> {
        Sender {
            osm,
            journal: &self.book,
            payload: &self.book.approved.payload,
            mapper: self.mapper,
            made_with: &self.made_with,
        }
    }
}

/// Sends one ticket, if it is ready.
pub async fn send(store: &Store, osm: &Osm<Client>, ticket_id: &str) -> Result<Outcome, SendError> {
    let Some(work) = Work::load(store, ticket_id).await.map_err(unsaved)? else {
        return Ok(Outcome::Nothing);
    };
    work.sender(osm).send(work.before.as_ref()).await
}

/// How a ticket's edit gets on, in the database.
struct Book<'a> {
    store: &'a Store,
    approved: Approved,
}

impl Journal for Book<'_> {
    /// The ID of the changeset in the database.
    type Upload = String;

    async fn begin(&self, comment: &str) -> Result<String, Unsaved> {
        let id = new_id();
        let write = async {
            let mut tx = self.store.write().await?;
            sending::add_changeset(&mut tx, &id, &self.approved, comment, now()).await?;
            tx.commit().await
        };
        write.await.map_err(unsaved)?;
        Ok(id)
    }

    async fn goes_into(&self, upload: &String, changeset: i64) -> Result<(), Unsaved> {
        let write = async {
            let mut tx = self.store.write().await?;
            sending::start_upload(&mut tx, upload, changeset).await?;
            tx.commit().await
        };
        write.await.map_err(unsaved)
    }

    async fn failed(&self, upload: &String, why: &str) -> Result<(), Unsaved> {
        let write = async {
            let mut tx = self.store.write().await?;
            sending::end_changeset(&mut tx, upload, Some(why), now()).await?;
            tx.commit().await
        };
        write.await.map_err(unsaved)
    }

    async fn arrived(
        &self,
        upload: Option<&String>,
        object: Option<&Object>,
    ) -> Result<(), Unsaved> {
        let (id, time) = (self.approved.ticket_id.as_str(), now());
        let upload = upload.map(String::as_str);
        let done = object.map(|object| Uploaded {
            old_id: object.id,
            object: object.name(),
            version: object.version,
        });
        let write = async {
            let mut tx = self.store.write().await?;
            let approval = &self.approved.approval_id;
            sending::add_result(&mut tx, approval, upload, done, time).await?;
            let position = position(&mut tx, id).await?;
            let element = object.map(|object| object.element(position));
            sending::end(&mut tx, id, None, element.as_ref(), time).await?;
            if let Some(upload) = upload {
                sending::end_changeset(&mut tx, upload, None, time).await?;
            }
            tickets::set_send_problem(&mut tx, id, None).await?;
            tickets::set_state(&mut tx, id, TicketState::Sent, time).await?;
            tickets::add_event(&mut tx, id, Actor::Worker, "sent", &json!({}), time).await?;
            tx.commit().await
        };
        write.await.map_err(unsaved)
    }

    async fn back(&self, object: Option<&Object>, why: &'static str) -> Result<(), Unsaved> {
        let write = async {
            let mut tx = self.store.write().await?;
            come_back(&mut tx, &self.approved.ticket_id, why, object).await?;
            tx.commit().await
        };
        write.await.map_err(unsaved)
    }

    async fn knows(&self, changeset: i64) -> Result<bool, Unsaved> {
        let mut tx = self.store.read().await.map_err(unsaved)?;
        let known = sending::is_known(&mut tx, changeset).await;
        known.map_err(unsaved)
    }
}
