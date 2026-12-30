//! Does what the phone app does with the example photos, so that they are read before an app is opened.

use std::{collections::BTreeMap, fs, path::Path, sync::Arc, time::Duration};

use pinhole_ai::{cloudflare, photo, read};
use pinhole_api::{AskForWork, FoundPlace, NewReading, Taken, Task, ToFind, Work};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use tokio::time::sleep;

const ID: &str = "00000000-0000-4000-8000-000000000000";

#[derive(Clone)]
struct Phone {
    client: Client,
    server: String,
    session: String,
    /// By their hashes.
    photos: Arc<BTreeMap<String, Vec<u8>>>,
}

impl Phone {
    async fn call(&self, method: Method, path: &str, body: &Value) -> (StatusCode, Vec<u8>) {
        let request = self
            .client
            .request(method, format!("{}/api/v1{path}", self.server))
            .bearer_auth(&self.session)
            .json(body);
        let answer = request.send().await.unwrap();
        (answer.status(), answer.bytes().await.unwrap().into())
    }

    async fn get(&self, path: &str) -> Vec<u8> {
        let (status, body) = self.call(Method::GET, path, &Value::Null).await;
        assert!(status.is_success(), "{path}: {status}");
        body
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let (status, body) = self.call(Method::POST, path, &body).await;
        assert!(status.is_success(), "{path}: {status}");
        serde_json::from_slice(&body).unwrap_or_default()
    }

    async fn work_on(&self, task: &Task, work: &Work) {
        let path = |step: &str| format!("/work/{}/{step}", task.id);
        let Some(photo) = &task.photo else {
            let to_find: ToFind = serde_json::from_slice(&self.get(&path("places")).await).unwrap();
            let (model, places) = (&work.models.finds, &to_find.places);
            let mut found = None;
            if let Some(question) = cloudflare::find_place(model, &to_find.facts, places) {
                let answer = self.post(&path("answer"), question).await;
                found = Some(cloudflare::place_found(model, &answer, places).unwrap());
            }
            let found = json!(FoundPlace { found });
            self.post(&path("place"), found).await;
            return;
        };
        let picture = photo::for_model(&self.photos[&photo.sha256]).unwrap();
        let model = &work.models.reads;
        let question = cloudflare::read_photo(model, &picture.jpeg);
        let answer = self.post(&path("answer"), question).await;
        let facts = match cloudflare::photo_read(model, &answer) {
            Ok(facts) => facts,
            Err(why) => {
                let failed = json!({ "code": why.code, "detail": why.detail,
                                     "again_in_ms": null, "counts": true });
                self.post(&path("failed"), failed).await;
                return;
            }
        };
        let reading = json!(NewReading {
            photo_id: photo.id.clone(),
            model: model.clone(),
            prompt_version: read::PROMPT_VERSION,
            schema_version: read::SCHEMA_VERSION,
            sent_sha256: picture.sha256,
            sent_width: picture.width,
            sent_height: picture.height,
            facts,
        });
        self.post(&path("reading"), reading).await;
    }
}

/// Adds the photos next to this file, and works until nothing is left to do. The copies of the photos go
/// to `folder`, under the names that the app gives them. See phone/src/photos.rs.
pub(crate) async fn run(server: String, session: String, folder: &Path) {
    let mut phone = Phone {
        client: Client::new(),
        server,
        session,
        photos: Arc::default(),
    };
    fs::create_dir_all(folder).unwrap();
    let mut photos = BTreeMap::new();
    let mut files: Vec<_> = fs::read_dir(format!("{}/photos", super::FOLDER))
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    files.sort();
    for file in files {
        let bytes = fs::read(&file).unwrap();
        // One of them has none, to try that in the app.
        let Some(location) = Taken::of_photo(&bytes).location() else {
            continue;
        };
        let number = file.file_name().unwrap().to_string_lossy();
        let walk = format!("/walks/00000000-0000-7000-8000-00000000000{}", &number[..1]);
        let photo = photo::describe(&bytes, location).unwrap();
        let (status, _) = phone.call(Method::PUT, &walk, &json!({})).await;
        assert!(status.is_success(), "{walk}: {status}");
        phone.post(&format!("{walk}/photos"), json!(photo)).await;
        let copy = |size: &str| folder.join(format!("{size}-{}.jpg", photo.sha256));
        fs::write(copy("small"), photo::thumbnail(&bytes).unwrap()).unwrap();
        fs::write(copy("large"), photo::large(&bytes).unwrap()).unwrap();
        photos.insert(photo.sha256, bytes);
    }
    let ask = AskForWork {
        phone: ID.into(),
        doing: Vec::new(),
        photos: photos.keys().cloned().collect(),
        reads: 8,
        finds: 1,
    };
    phone.photos = Arc::new(photos);
    loop {
        let work: Work = serde_json::from_value(phone.post("/work", json!(ask)).await).unwrap();
        if work.left == 0 {
            return;
        }
        // One after the other is enough for places, and photos take two seconds each.
        let (photos, places): (Vec<_>, Vec<_>) =
            work.tasks.iter().partition(|task| task.photo.is_some());
        for task in places {
            phone.work_on(task, &work).await;
        }
        let mut all = tokio::task::JoinSet::new();
        let phone_and_work = std::sync::Arc::new((phone.clone(), work.clone()));
        for task in photos {
            let (task, shared) = (task.clone(), phone_and_work.clone());
            all.spawn(async move { shared.0.work_on(&task, &shared.1).await });
        }
        all.join_all().await;
        sleep(Duration::from_millis(50)).await;
    }
}
