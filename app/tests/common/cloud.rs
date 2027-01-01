//! A local instance of the production Worker. The phone reaches it through World so tests can lose replies.
use axum::{
    body::{Body, to_bytes},
    extract::Request,
    response::Response,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    net::SocketAddr,
    process::{Child, Command, Stdio},
};

pub(crate) struct Cloud {
    child: Child,
    pub(crate) url: String,
}

impl Drop for Cloud {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        self.child.wait().unwrap();
    }
}

impl Cloud {
    pub(crate) fn start(world: SocketAddr, dollars: f64) -> Self {
        let mut child = Command::new("node")
            .arg("../worker/phone-tests.mjs")
            .arg(format!("http://{world}"))
            .arg(dollars.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut url = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut url)
            .unwrap();
        assert!(
            url.starts_with("http://127.0.0.1:"),
            "Worker failed to start. Run npm ci in worker/"
        );
        Self {
            child,
            url: url.trim().into(),
        }
    }

    pub(crate) fn admin(&self, path: &str, data: Option<Value>) -> Value {
        let url = format!("{}/{path}", self.url);
        let auth = "Bearer only for the phone integration tests";
        let mut response = match data {
            Some(body) => ureq::post(url)
                .header("Authorization", auth)
                .send(body.to_string())
                .unwrap(),
            None => ureq::get(url).header("Authorization", auth).call().unwrap(),
        };
        if response.status() == 204 {
            return Value::Null;
        }
        serde_json::from_slice(&response.body_mut().read_to_vec().unwrap()).unwrap()
    }

    pub(crate) fn give(&self) {
        let code = self.admin("admin/phones", None)[0]["code"].clone();
        self.admin("admin/give", Some(json!({"code":code,"dollars":1})));
    }
}

pub(crate) async fn forward(url: String, request: Request) -> Response {
    let (mut parts, body) = request.into_parts();
    parts.uri = format!("{url}{}", parts.uri).parse().unwrap();
    parts.headers.remove("host");
    // The Worker's stand-in for Cloudflare calls even an empty answer compressed, which nobody can unpack.
    let plain = axum::http::HeaderValue::from_static("identity");
    parts.headers.insert("accept-encoding", plain);
    let bytes = to_bytes(body, usize::MAX).await.unwrap();
    tokio::task::spawn_blocking(move || {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent();
        let response = agent
            .run(Request::from_parts(parts, bytes.as_ref()))
            .unwrap();
        let (mut parts, mut body) = response.into_parts();
        // This was about the other connection. Here, it would end the one that the phone wants to use again.
        parts.headers.remove("transfer-encoding");
        Response::from_parts(parts, Body::from(body.read_to_vec().unwrap()))
    })
    .await
    .unwrap()
}
