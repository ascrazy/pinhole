//! What OpenStreetMap has around the photos of a walk. It is read once for all of them.

use std::{sync::Arc, time::Duration};

use pinhole_api::Nearby;
use tokio::sync::Semaphore;

use crate::{
    app::{new_id, now},
    flights::{Flight, Flights},
    places::{
        self, Element, Point,
        overpass::{Area, Overpass},
    },
    queue::millis,
    remote::RemoteError,
    store::{Store, places as stored, tickets::Ticket},
};

/// Phones often reuse an old position, so look much further than a street is wide.
pub const REACH: f64 = 300.0;
/// What is read around each photo. The rest is for the doors next to it, which then need no request.
pub const RADIUS: u32 = 340;
/// What the model gets to choose from.
const NEAR: f64 = 250.0;
const MOST: usize = 120;
/// How long a walk's surroundings are used before they are read again.
const FRESH: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Clone)]
pub struct Surroundings {
    store: Arc<Store>,
    overpass: Overpass,
    /// By walk.
    flights: Arc<Flights<Result<(), RemoteError>>>,
    /// Overpass belongs to volunteers, so it gets one request after the other.
    turn: Arc<Semaphore>,
}

/// The places that may be on a photo, closest first, and how many more there are.
pub struct Near {
    pub places: Vec<(Element, f64)>,
    pub left_out: usize,
}

impl Near {
    pub fn of(area: &Area, point: Point) -> Self {
        let mut places = places::near(&area.places, point, NEAR);
        let left_out = places.len().saturating_sub(MOST);
        places.truncate(MOST);
        Self { places, left_out }
    }

    /// As the model gets them.
    pub fn view(&self) -> Vec<Nearby> {
        let view = |(place, distance): &(Element, f64)| Nearby {
            object: place.object,
            tags: place.tags.clone(),
            distance_m: *distance,
        };
        self.places.iter().map(view).collect()
    }
}

impl Surroundings {
    pub fn new(store: Arc<Store>, overpass: Overpass) -> Self {
        Self {
            store,
            overpass,
            flights: Arc::default(),
            turn: Arc::new(Semaphore::new(1)),
        }
    }

    pub fn is_busy(&self) -> bool {
        !self.flights.is_empty()
    }

    /// What is stored, if it is new enough and includes this point.
    pub async fn known(&self, ticket: &Ticket, point: Point) -> sqlx::Result<Option<Area>> {
        let mut tx = self.store.read().await?;
        let area = stored::area(&mut tx, &ticket.walk_id, now() - millis(FRESH)).await?;
        Ok(area.filter(|area| has_houses(area) && area.covers(point, REACH)))
    }

    /// Reads what is not known around the walk.
    pub fn fetch(&self, walk_id: &str) -> Flight<Result<(), RemoteError>> {
        let (this, walk) = (self.clone(), walk_id.to_owned());
        self.flights.start(walk_id, async move {
            this.read(&walk).await.map_err(|error| match error {
                Trouble::Remote(error) => error,
                Trouble::Database(error) => {
                    tracing::error!(%error, "cannot store the map around a walk");
                    RemoteError::unavailable("our database did not work")
                }
            })
        })
    }

    /// Only what is around new photos is read, because a walk often arrives one photo after the other.
    async fn read(&self, walk_id: &str) -> Result<(), Trouble> {
        #[expect(clippy::expect_used, reason = "nothing closes it")]
        let _turn = self.turn.acquire().await.expect("never closed");
        let since = now() - millis(FRESH);
        let points = {
            let mut tx = self.store.read().await?;
            let mut points = stored::points_of_walk(&mut tx, walk_id).await?;
            let known = stored::area(&mut tx, walk_id, since).await?;
            if let Some(area) = known.filter(has_houses) {
                points.retain(|point| !area.covers(*point, REACH));
            }
            points
        };
        if points.is_empty() {
            return Ok(());
        }
        let started = std::time::Instant::now();
        let area = self.overpass.area(&points, RADIUS).await?;
        tracing::info!(
            points = points.len(),
            places = area.places.len(),
            ms = started.elapsed().as_millis(),
            "read the map around a walk"
        );
        let mut tx = self.store.write().await?;
        // Read again, because a place may have been sent in the meantime.
        let known = stored::area(&mut tx, walk_id, since).await?;
        match known.filter(has_houses) {
            Some(mut known) => {
                known.add(area);
                stored::extend_area(&mut tx, walk_id, &known).await?;
            }
            None => stored::set_area(&mut tx, &new_id(), walk_id, &area, now()).await?,
        }
        tx.commit().await?;
        Ok(())
    }
}

/// One from before the app asked for houses is read again.
fn has_houses(area: &Area) -> bool {
    area.houses.is_some()
}

enum Trouble {
    Remote(RemoteError),
    Database(sqlx::Error),
}

impl From<RemoteError> for Trouble {
    fn from(error: RemoteError) -> Self {
        Self::Remote(error)
    }
}

impl From<sqlx::Error> for Trouble {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}
