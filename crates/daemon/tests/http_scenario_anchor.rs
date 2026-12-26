//! Scenario content corrections preserve identity and validate the merged anchor.

use sdi_daemon::AppState;
use sdi_db::Paths;
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Arc, time::Duration};

struct Server {
    base: String,
    directory: PathBuf,
    handle: tokio::task::JoinHandle<()>,
    client: reqwest::Client,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.handle.abort();
        std::fs::remove_dir_all(&self.directory).expect("remove test database");
    }
}

impl Server {
    async fn new() -> Self {
        let directory = std::env::temp_dir().join(format!("scenario-anchor-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&directory).unwrap();
        let paths = Arc::new(Paths {
            data: directory.clone(),
            cache: directory.clone(),
            config: directory.clone(),
            state: directory.clone(),
            db_file: directory.join("sdi.db"),
            pid_file: directory.join("sdid.pid"),
            port_file: directory.join("sdid.port"),
            socket_file: directory.join("sdid.sock"),
            log_file: directory.join("sdid.log"),
            lock_file: directory.join("sdid.lock"),
        });
        let state = AppState::new(sdi_db::open(&paths).unwrap(), paths);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            axum::serve(listener, sdi_daemon::router::build(state))
                .await
                .unwrap();
        });
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        Self {
            base,
            directory,
            handle,
            client,
        }
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let response = self
            .client
            .post(format!("{}{path}", self.base))
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body: Value = response.json().await.unwrap();
        assert!(status.is_success(), "{path}: {status}: {body}");
        body
    }

    async fn get(&self, path: &str) -> Value {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        response.json().await.unwrap()
    }

    async fn put(&self, id: &str, body: &Value) -> reqwest::Response {
        self.client
            .put(format!("{}/scenarios/{id}", self.base))
            .json(body)
            .send()
            .await
            .unwrap()
    }

    async fn project_flow(&self, key: &str) -> (String, String, String) {
        let project = self
            .post(
                "/projects",
                json!({"key":key,"name":key,"slug":key.to_lowercase()}),
            )
            .await;
        let project_id = project["id"].as_str().unwrap();
        let plan = self
            .post(
                "/plans",
                json!({"project_id":project_id,"short_code":"ANCHOR","title":"Anchor corrections"}),
            )
            .await;
        let persona = self
            .post(
                &format!("/projects/{project_id}/ssot-nodes"),
                json!({
                "short_code":format!("{key}-BUYER"),"kind":"Persona","title":"Buyer",
                    "facets_json":"{\"business\":{\"purpose\":\"Complete a purchase\"}}"
                }),
            )
            .await;
        let flow = self.post(&format!("/projects/{project_id}/user-flows"), json!({
                "short_code":format!("{key}-CHECKOUT"),"persona_id":persona["id"],"purpose":"Complete checkout",
            "steps_json":"[{\"idx\":0,\"description\":\"cart\"},{\"idx\":1,\"description\":\"pay\"}]",
            "covers_capabilities_json":"[]"
        })).await;
        (
            project_id.into(),
            plan["id"].as_str().unwrap().into(),
            flow["id"].as_str().unwrap().into(),
        )
    }

    async fn scenario(&self, plan: &str, flow: &str) -> Value {
        self.post(
            "/scenarios",
            json!({
                "plan_id":plan,"short_code":"PAY","given":"a cart","when":"paying","then":"receipt",
                "confirmed":true,"produced_by":"author","verified_by":"reviewer",
                "claimed_resources_json":"[\"checkout/**\"]","tags":["checkout"],
                "belongs_to_flow_id":flow,"covers_flow_step":"0"
            }),
        )
        .await
    }
}

fn content() -> Value {
    json!({"given":"a full cart","when":"paying successfully","then":"one receipt"})
}

#[tokio::test]
async fn corrections_preserve_claims_retirement_and_comment_history() {
    let server = Server::new().await;
    let (project, plan, flow) = server.project_flow("ANCHOR").await;
    let scenario = server.scenario(&plan, &flow).await;
    let id = scenario["id"].as_str().unwrap();
    let comment = server
        .post(
            "/comments",
            json!({"project_id":project,"scenario_id":id,"body":"Review history"}),
        )
        .await;
    server
        .post(&format!("/scenarios/{id}/claim"), json!({}))
        .await;
    server
        .post(&format!("/scenarios/{id}/retire"), json!({}))
        .await;
    let before = server.get(&format!("/scenarios/{id}")).await;

    let mut update = content();
    update["covers_flow_step"] = json!("1");
    let response = server.put(id, &update).await;
    assert!(response.status().is_success());
    let after: Value = response.json().await.unwrap();
    assert_eq!(after["belongs_to_flow_id"], flow);
    assert_eq!(after["covers_flow_step"], "1");
    assert_eq!(after["given"], update["given"]);
    assert_eq!(after["when"], update["when"]);
    assert_eq!(after["then"], update["then"]);
    for (key, value) in before.as_object().unwrap() {
        if !["given", "when", "then", "updated_at", "covers_flow_step"].contains(&key.as_str()) {
            assert_eq!(&after[key], value, "preserved {key}");
        }
    }
    let comments = server.get(&format!("/comments?scenario_id={id}")).await;
    assert_eq!(comments["comments"], json!([comment]));

    assert!(server.put(id, &content()).await.status().is_success());
    assert_eq!(
        server.get(&format!("/scenarios/{id}")).await["covers_flow_step"],
        "1"
    );
    let mut clear = content();
    clear["belongs_to_flow_id"] = Value::Null;
    clear["covers_flow_step"] = Value::Null;
    assert!(server.put(id, &clear).await.status().is_success());
    let cleared = server.get(&format!("/scenarios/{id}")).await;
    assert!(cleared["belongs_to_flow_id"].is_null());
    assert!(cleared["covers_flow_step"].is_null());
    let mut restore = content();
    restore["belongs_to_flow_id"] = json!(flow);
    restore["covers_flow_step"] = json!("0");
    assert!(server.put(id, &restore).await.status().is_success());

    let flows = server.get(&format!("/projects/{project}/user-flows")).await;
    let original_flow = flows["flows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| candidate["id"] == flow)
        .unwrap();
    let other_flow = server.post(&format!("/projects/{project}/user-flows"), json!({
        "short_code":"SECOND","persona_id":original_flow["persona_id"],"purpose":"Another checkout journey",
        "steps_json":"[{\"idx\":0,\"description\":\"cart\"}]","covers_capabilities_json":"[]"
    })).await;
    let mut move_flow = content();
    move_flow["belongs_to_flow_id"] = other_flow["id"].clone();
    let response = server.put(id, &move_flow).await;
    assert!(response.status().is_success());
    let moved: Value = response.json().await.unwrap();
    assert_eq!(moved["belongs_to_flow_id"], other_flow["id"]);
    assert_eq!(moved["covers_flow_step"], "0");
}

#[tokio::test]
async fn invalid_merged_anchors_and_gwt_leave_the_entire_row_unchanged() {
    let server = Server::new().await;
    let (_, plan, flow) = server.project_flow("LOCAL").await;
    let (_, _, foreign_flow) = server.project_flow("FOREIGN").await;
    let scenario = server.scenario(&plan, &flow).await;
    let id = scenario["id"].as_str().unwrap();
    let before = server.get(&format!("/scenarios/{id}")).await;
    let invalid = [
        json!({"belongs_to_flow_id":foreign_flow}),
        json!({"belongs_to_flow_id":"UF-does-not-exist"}),
        json!({"covers_flow_step":"404"}),
        json!({"covers_flow_step":"01"}),
        json!({"covers_flow_step":null}),
        json!({"belongs_to_flow_id":null}),
        json!({"given":" ","covers_flow_step":"1"}),
        json!({"covers_flow_step":1}),
    ];
    for extra in invalid {
        let mut body = content();
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(
            server.put(id, &body).await.status().is_client_error(),
            "{body}"
        );
        assert_eq!(
            server.get(&format!("/scenarios/{id}")).await,
            before,
            "{body}"
        );
    }
    assert!(server
        .put(id, &json!({"covers_flow_step":"1"}))
        .await
        .status()
        .is_client_error());
    assert_eq!(server.get(&format!("/scenarios/{id}")).await, before);
    assert_eq!(
        server.put("SCN-does-not-exist", &content()).await.status(),
        reqwest::StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn creation_uses_the_same_anchor_integrity_rules() {
    let server = Server::new().await;
    let (_, plan, flow) = server.project_flow("CREATE").await;
    let (_, _, foreign_flow) = server.project_flow("OTHER").await;
    for (index, anchor) in [
        json!({"belongs_to_flow_id":flow}),
        json!({"covers_flow_step":"0"}),
        json!({"belongs_to_flow_id":foreign_flow,"covers_flow_step":"0"}),
        json!({"belongs_to_flow_id":flow,"covers_flow_step":"01"}),
        json!({"belongs_to_flow_id":"missing","covers_flow_step":"0"}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut body = content();
        body["plan_id"] = json!(plan);
        body["short_code"] = json!(format!("INVALID-{index}"));
        body.as_object_mut()
            .unwrap()
            .extend(anchor.as_object().unwrap().clone());
        let response = server
            .client
            .post(format!("{}/scenarios", server.base))
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(response.status().is_client_error(), "{body}");
    }
    let listed = server.get(&format!("/scenarios?plan_id={plan}")).await;
    assert_eq!(listed["scenarios"], json!([]));
    let mut unanchored = content();
    unanchored["plan_id"] = json!(plan);
    unanchored["short_code"] = json!("UNANCHORED");
    server.post("/scenarios", unanchored).await;
    server.scenario(&plan, &flow).await;
}
