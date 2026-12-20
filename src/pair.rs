//! A separate listener with one in-memory draft. Only the local workbench
//! can commit a reviewed version, using the original disk revision.
use crate::{
    files::{self, Problem, Result},
    mcp::required,
    phone_preview,
    projects::{Project, Projects},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const LIMIT: usize = 256 * 1024;
#[derive(Default)]
pub struct Rooms(Mutex<HashMap<String, Arc<Room>>>);
struct Room {
    host: String,
    key: String,
    path: String,
    revision: Option<String>,
    crlf: bool,
    draft: Mutex<Draft>,
    stop: CancellationToken,
}
struct Draft {
    version: u64,
    text: String,
    peers: HashMap<String, Instant>,
}

impl Draft {
    fn sync(&mut self, input: &Value) -> Result<Value> {
        let client = required(input, "client")?;
        if client.len() > 64 {
            return Err(Problem::new(400, "Invalid editor ID."));
        }
        self.peers
            .retain(|_, at| at.elapsed() < Duration::from_secs(8));
        if self.peers.len() >= 16 && !self.peers.contains_key(client) {
            return Err(Problem::new(429, "This room is full."));
        }
        self.peers.insert(client.to_string(), Instant::now());
        let current = input["version"] == self.version;
        if current && let Some(text) = input["text"].as_str() {
            if text.len() > LIMIT || text.contains(['\0', '\r']) {
                return Err(Problem::new(422, "Use plain text up to 256 KiB."));
            }
            if text != self.text {
                self.text = text.to_owned();
                self.version += 1;
            }
        }
        Ok(
            json!({"accepted":current,"version":self.version,"text":(!current).then_some(&self.text),"editors":self.peers.len()}),
        )
    }
}
impl Rooms {
    pub fn close(&self, id: &str) {
        if let Some(room) = self.0.lock().unwrap().remove(id) {
            room.stop.cancel()
        }
    }
    pub fn status(&self, project: &Project) -> Value {
        let mut rooms = self.0.lock().unwrap();
        rooms.retain(|_, room| !room.stop.is_cancelled());
        if let Some(room) = rooms.get(&project.id) {
            let draft = room.draft.lock().unwrap();
            json!({"url":format!("http://{}/#{}",room.host,room.key),"path":room.path,"version":draft.version,"text":draft.text})
        } else {
            json!({"address":phone_preview::suggested_address()})
        }
    }
    pub async fn manage(
        &self,
        projects: &Projects,
        project: &Project,
        input: &Value,
        js: Bytes,
        wasm: Bytes,
    ) -> Result<Value> {
        match required(input, "action")? {
            "start" => {
                let path = required(input, "path")?;
                if !path.starts_with("lib/") || !path.ends_with(".dart") {
                    return Err(Problem::new(400, "Choose a Dart file in lib."));
                }
                let source = projects.file(project, path)?;
                if source.revision.as_deref() != crate::mcp::revision(input)? {
                    return Err(Problem::new(409, "Reload this file before sharing."));
                }
                let normalized = source.content.replace("\r\n", "\n");
                let crlf = source.content.contains("\r\n");
                if source.content.len() > LIMIT
                    || normalized.contains('\r')
                    || crlf && normalized.replace('\n', "\r\n") != source.content
                {
                    return Err(Problem::new(
                        422,
                        "Use a file up to 256 KiB with consistent line endings.",
                    ));
                }
                let listener = TcpListener::bind((phone_preview::address(input)?, 0))
                    .await
                    .map_err(|_| Problem::new(422, "Choose an available local network address."))?;
                let room = Arc::new(Room {
                    host: listener.local_addr()?.to_string(),
                    key: files::random_token(32)?,
                    path: path.into(),
                    revision: source.revision,
                    crlf,
                    draft: Mutex::new(Draft {
                        version: 1,
                        text: normalized,
                        peers: HashMap::new(),
                    }),
                    stop: CancellationToken::new(),
                });
                {
                    let mut rooms = self.0.lock().unwrap();
                    if rooms
                        .get(&project.id)
                        .is_some_and(|r| !r.stop.is_cancelled())
                    {
                        return Err(Problem::new(409, "Open the existing session first."));
                    }
                    rooms.insert(project.id.clone(), room.clone());
                }
                let router =
                    Router::new()
                        .route(
                            "/",
                            get(|| async { axum::response::Html(include_str!("../ui/pair.html")) }),
                        )
                        .route(
                            "/boot.js",
                            get(|| async {
                                (
                                    [(header::CONTENT_TYPE, "text/javascript")],
                                    crate::server::LOADER,
                                )
                            }),
                        )
                        .route(
                            "/freeflow_web.js",
                            get(move || async move {
                                ([(header::CONTENT_TYPE, "text/javascript")], js)
                            }),
                        )
                        .route(
                            "/freeflow_web_bg.wasm",
                            get(move || async move {
                                ([(header::CONTENT_TYPE, "application/wasm")], wasm)
                            }),
                        )
                        .route("/api/sync", post(sync))
                        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
                        .layer(middleware::from_fn_with_state(room.clone(), access))
                        .with_state(room.clone());
                tokio::spawn(async move {
                    let stop = room.stop.clone();
                    let _ = axum::serve(
                        listener,
                        router.into_make_service_with_connect_info::<SocketAddr>(),
                    )
                    .with_graceful_shutdown(async move {
                        let _ =
                            tokio::time::timeout(Duration::from_secs(7200), stop.cancelled()).await;
                        stop.cancel();
                    })
                    .await;
                    room.stop.cancel();
                });
                Ok(self.status(project))
            }
            action @ ("stop" | "apply") => {
                let mut rooms = self.0.lock().unwrap();
                let room = rooms.get(&project.id).ok_or_else(stale)?;
                let draft = room.draft.lock().unwrap();
                if room.stop.is_cancelled()
                    || input["url"] != format!("http://{}/#{}", room.host, room.key)
                    || action == "apply" && input["version"] != draft.version
                {
                    return Err(stale());
                }
                if action == "apply" {
                    let text = if room.crlf {
                        draft.text.replace('\n', "\r\n")
                    } else {
                        draft.text.clone()
                    };
                    projects.save(project, &room.path, text, room.revision.as_deref())?;
                }
                room.stop.cancel();
                drop(draft);
                rooms.remove(&project.id);
                Ok(json!({"closed":true}))
            }
            _ => Err(Problem::new(400, "Unknown session action.")),
        }
    }
}
fn stale() -> Problem {
    Problem::new(409, "The session changed. Refresh the review first.")
}
async fn sync(State(room): State<Arc<Room>>, Json(input): Json<Value>) -> Result<Json<Value>> {
    let mut draft = room.draft.lock().unwrap();
    if room.stop.is_cancelled() {
        return Err(stale());
    }
    let mut response = draft.sync(&input)?;
    response["path"] = json!(room.path);
    Ok(Json(response))
}
async fn access(
    State(room): State<Arc<Room>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();
    let valid_peer = matches!(peer,SocketAddr::V4(addr) if addr.ip().is_private()||addr.ip().is_link_local()||addr.ip().is_loopback());
    if !valid_peer
        || room.stop.is_cancelled()
        || req.uri().scheme().is_some()
        || !headers
            .get(header::HOST)
            .is_some_and(|v| v == room.host.as_str())
        || req.uri().path() == "/api/sync"
            && (!headers
                .get(header::ORIGIN)
                .is_some_and(|v| v == format!("http://{}", room.host).as_str())
                || !headers
                    .get("x-freeflow-token")
                    .is_some_and(|v| bool::from(v.as_bytes().ct_eq(room.key.as_bytes()))))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut response = next.run(req).await;
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    ] {
        response
            .headers_mut()
            .insert(name, axum::http::HeaderValue::from_static(value));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_edits_require_rebase() {
        let mut draft = Draft {
            version: 1,
            text: "original".into(),
            peers: HashMap::new(),
        };
        assert_eq!(
            draft
                .sync(&json!({"client":"one","version":1,"text":"first"}))
                .unwrap()["version"],
            2
        );
        let other = draft
            .sync(&json!({"client":"two","version":1,"text":"second"}))
            .unwrap();
        assert_eq!(other["accepted"], false);
        assert_eq!(other["text"], "first");
        assert_eq!(other["editors"], 2);
        assert!(
            draft
                .sync(&json!({"client":"one","version":2,"text":"\0"}))
                .is_err()
        );
        assert_eq!(draft.text, "first");
    }
}
