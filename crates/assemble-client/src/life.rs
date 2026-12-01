//! 私有生活记录与整理结果；只有具名路由，凭据继续留在统一请求管线。
use assemble_protocol::life::{
    Capture, CaptureCreate, CapturePage, CaptureQuery, CaptureUpdate, LeaseInput, Proposal,
    ProposalApplied, ProposalApply, Review, ReviewClaim, ReviewClaimInput, ReviewDetail,
    ReviewFail, ReviewInputQuery, ReviewInputs, ReviewLease, ReviewList, ReviewSaveSelected,
    ReviewSubmit, Task, TaskCreate, TaskList, TaskUpdate, valid_request_id, valid_result,
    valid_selected_review, valid_task, valid_text,
};
use assemble_protocol::primitives::is_valid_id;
use assemble_protocol::schedule::Versioned;
use reqwest::Method;
use serde::{Serialize, de::DeserializeOwned};

use crate::{Client, ClientError, RequestOptions};

const MAX_REPLY_BYTES: usize = 8 * 1024 * 1024;

fn segment(id: &str) -> Result<&str, ClientError> {
    if is_valid_id(id) && !matches!(id, "." | "..") {
        Ok(id)
    } else {
        Err(ClientError::InvalidRequest)
    }
}

fn require(condition: bool) -> Result<(), ClientError> {
    if condition {
        Ok(())
    } else {
        Err(ClientError::InvalidRequest)
    }
}

fn payload(input: &impl Serialize) -> Result<serde_json::Value, ClientError> {
    serde_json::to_value(input).map_err(|_| ClientError::InvalidRequest)
}

impl Client {
    async fn life_json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        query: Vec<(&'static str, String)>,
        body: Option<serde_json::Value>,
        options: &RequestOptions<'_>,
    ) -> Result<T, ClientError> {
        let response = self
            .json_request(method, path, query, body, options)
            .await?;
        let bytes = crate::media::bounded_body(response, MAX_REPLY_BYTES, options).await?;
        serde_json::from_slice(&bytes).map_err(|_| ClientError::InvalidResponse)
    }

    pub async fn life_capture_list(
        &self,
        query: &CaptureQuery,
        options: &RequestOptions<'_>,
    ) -> Result<CapturePage, ClientError> {
        require(
            query.after >= 0
                && query.through.is_none_or(|through| through >= query.after)
                && (1..=100).contains(&query.page_size),
        )?;
        let mut pairs = vec![
            ("after", query.after.to_string()),
            ("pageSize", query.page_size.to_string()),
        ];
        if let Some(through) = query.through {
            pairs.push(("through", through.to_string()));
        }
        self.life_json(Method::GET, "/v1/life/captures", pairs, None, options)
            .await
    }

    pub async fn life_capture_get(
        &self,
        id: &str,
        options: &RequestOptions<'_>,
    ) -> Result<Capture, ClientError> {
        self.life_json(
            Method::GET,
            &format!("/v1/life/captures/{}", segment(id)?),
            vec![],
            None,
            options,
        )
        .await
    }

    pub async fn life_capture_create(
        &self,
        input: &CaptureCreate,
        options: &RequestOptions<'_>,
    ) -> Result<Capture, ClientError> {
        require(
            valid_request_id(&input.request_id)
                && valid_text(&input.text)
                && input.timezone == assemble_protocol::life::TIMEZONE,
        )?;
        self.life_json(
            Method::POST,
            "/v1/life/captures",
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }

    pub async fn life_capture_update(
        &self,
        id: &str,
        input: &CaptureUpdate,
        options: &RequestOptions<'_>,
    ) -> Result<Capture, ClientError> {
        require(input.version > 0 && input.version < i64::MAX && valid_text(&input.text))?;
        self.life_json(
            Method::PUT,
            &format!("/v1/life/captures/{}", segment(id)?),
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }

    pub async fn life_capture_remove(
        &self,
        id: &str,
        version: i64,
        options: &RequestOptions<'_>,
    ) -> Result<Capture, ClientError> {
        require(version > 0 && version < i64::MAX)?;
        self.life_json(
            Method::DELETE,
            &format!("/v1/life/captures/{}", segment(id)?),
            vec![],
            Some(payload(&Versioned { version })?),
            options,
        )
        .await
    }

    pub async fn life_review_list(
        &self,
        options: &RequestOptions<'_>,
    ) -> Result<ReviewList, ClientError> {
        self.life_json(Method::GET, "/v1/life/reviews", vec![], None, options)
            .await
    }

    pub async fn life_review_get(
        &self,
        id: &str,
        options: &RequestOptions<'_>,
    ) -> Result<ReviewDetail, ClientError> {
        self.life_json(
            Method::GET,
            &format!("/v1/life/reviews/{}", segment(id)?),
            vec![],
            None,
            options,
        )
        .await
    }

    pub async fn life_review_claim(
        &self,
        input: &ReviewClaimInput,
        options: &RequestOptions<'_>,
    ) -> Result<ReviewClaim, ClientError> {
        require(valid_request_id(&input.request_id))?;
        self.life_json(
            Method::POST,
            "/v1/life/reviews/claim",
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }

    pub async fn life_review_heartbeat(
        &self,
        id: &str,
        input: &LeaseInput,
        options: &RequestOptions<'_>,
    ) -> Result<ReviewLease, ClientError> {
        require(input.fence > 0)?;
        self.life_json(
            Method::POST,
            &format!("/v1/life/reviews/{}/heartbeat", segment(id)?),
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }

    pub async fn life_review_inputs(
        &self,
        id: &str,
        query: &ReviewInputQuery,
        options: &RequestOptions<'_>,
    ) -> Result<ReviewInputs, ClientError> {
        require(query.fence > 0 && query.after >= 0 && (1..=100).contains(&query.page_size))?;
        self.life_json(
            Method::GET,
            &format!("/v1/life/reviews/{}/inputs", segment(id)?),
            vec![
                ("fence", query.fence.to_string()),
                ("after", query.after.to_string()),
                ("pageSize", query.page_size.to_string()),
            ],
            None,
            options,
        )
        .await
    }

    pub async fn life_review_submit(
        &self,
        id: &str,
        input: &ReviewSubmit,
        options: &RequestOptions<'_>,
    ) -> Result<ReviewDetail, ClientError> {
        require(
            input.fence > 0 && valid_request_id(&input.request_id) && valid_result(&input.result),
        )?;
        self.life_json(
            Method::POST,
            &format!("/v1/life/reviews/{}/result", segment(id)?),
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }

    /// 用户明确选取来源的补记不消费自动整理水位，也不领取执行租约。
    pub async fn life_review_save_selected(
        &self,
        input: &ReviewSaveSelected,
        options: &RequestOptions<'_>,
    ) -> Result<ReviewDetail, ClientError> {
        require(valid_selected_review(input))?;
        self.life_json(
            Method::POST,
            "/v1/life/reviews/selected",
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }

    pub async fn life_review_fail(
        &self,
        id: &str,
        input: &ReviewFail,
        options: &RequestOptions<'_>,
    ) -> Result<Review, ClientError> {
        require(input.fence > 0)?;
        self.life_json(
            Method::POST,
            &format!("/v1/life/reviews/{}/fail", segment(id)?),
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }

    pub async fn life_review_retry(
        &self,
        id: &str,
        version: i64,
        options: &RequestOptions<'_>,
    ) -> Result<Review, ClientError> {
        require(version > 0 && version < i64::MAX)?;
        self.life_json(
            Method::POST,
            &format!("/v1/life/reviews/{}/retry", segment(id)?),
            vec![],
            Some(payload(&Versioned { version })?),
            options,
        )
        .await
    }

    pub async fn life_task_list(
        &self,
        options: &RequestOptions<'_>,
    ) -> Result<TaskList, ClientError> {
        self.life_json(Method::GET, "/v1/life/tasks", vec![], None, options)
            .await
    }

    pub async fn life_task_create(
        &self,
        input: &TaskCreate,
        options: &RequestOptions<'_>,
    ) -> Result<Task, ClientError> {
        require(valid_request_id(&input.request_id) && valid_task(&input.content))?;
        self.life_json(
            Method::POST,
            "/v1/life/tasks",
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }

    pub async fn life_task_update(
        &self,
        id: &str,
        input: &TaskUpdate,
        options: &RequestOptions<'_>,
    ) -> Result<Task, ClientError> {
        require(input.version > 0 && input.version < i64::MAX && valid_task(&input.content))?;
        self.life_json(
            Method::PUT,
            &format!("/v1/life/tasks/{}", segment(id)?),
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }

    pub async fn life_task_remove(
        &self,
        id: &str,
        version: i64,
        options: &RequestOptions<'_>,
    ) -> Result<(), ClientError> {
        require(version > 0 && version < i64::MAX)?;
        self.json_request(
            Method::DELETE,
            &format!("/v1/life/tasks/{}", segment(id)?),
            vec![],
            Some(payload(&Versioned { version })?),
            options,
        )
        .await?;
        Ok(())
    }

    pub async fn life_proposal_apply(
        &self,
        id: &str,
        input: &ProposalApply,
        options: &RequestOptions<'_>,
    ) -> Result<ProposalApplied, ClientError> {
        require(input.version > 0 && valid_request_id(&input.request_id))?;
        self.life_json(
            Method::POST,
            &format!("/v1/life/proposals/{}/apply", segment(id)?),
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }

    pub async fn life_proposal_dismiss(
        &self,
        id: &str,
        input: &ProposalApply,
        options: &RequestOptions<'_>,
    ) -> Result<Proposal, ClientError> {
        require(input.version > 0 && valid_request_id(&input.request_id))?;
        self.life_json(
            Method::POST,
            &format!("/v1/life/proposals/{}/dismiss", segment(id)?),
            vec![],
            Some(payload(input)?),
            options,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::body::{Body, Bytes};
    use axum::extract::{Query, State};
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::Value;
    use tokio_util::sync::CancellationToken;

    use super::*;

    async fn start(app: Router) -> (Client, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = Client::new(
            crate::ServerOrigin::parse(&format!("http://{}", listener.local_addr().unwrap()))
                .unwrap(),
        )
        .unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (client, server)
    }

    #[tokio::test]
    async fn mutation_body_and_page_watermark_survive_the_wire_without_credentials() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../../apps/ios/Fixtures/life.json")).unwrap();
        let created = fixture["capture"].clone();
        let expected = fixture["captureCreate"].clone();
        let pages = fixture["capturePages"].as_array().unwrap().clone();
        let count = Arc::new(AtomicUsize::new(0));
        let app = Router::new()
            .route(
                "/v1/life/captures",
                post(move |headers: HeaderMap, Json(input): Json<Value>| {
                    let expected = expected.clone();
                    let created = created.clone();
                    async move {
                        assert_eq!(
                            headers["authorization"],
                            "Bearer synthetic-life-client-token"
                        );
                        assert_eq!(input, expected);
                        Json(created)
                    }
                })
                .get(
                    move |State(count): State<Arc<AtomicUsize>>,
                          Query(query): Query<HashMap<String, String>>| {
                        let pages = pages.clone();
                        async move {
                            let index = count.fetch_add(1, Ordering::SeqCst);
                            assert_eq!(query["pageSize"], "1");
                            if index == 0 {
                                assert_eq!(query["after"], "0");
                                assert!(!query.contains_key("through"));
                            } else {
                                assert_eq!(query["after"], "3");
                                assert_eq!(query["through"], "4");
                            }
                            Json(pages[index].clone())
                        }
                    },
                ),
            )
            .with_state(count.clone());
        let (client, server) = start(app).await;
        client.set_bearer(Some(assemble_store::secret::SecretString::new(
            "synthetic-life-client-token",
        )));
        let cancel = CancellationToken::new();
        let options = RequestOptions::new(&cancel);
        let input: CaptureCreate =
            serde_json::from_value(fixture["captureCreate"].clone()).unwrap();
        let saved = client.life_capture_create(&input, &options).await.unwrap();
        assert!(
            !serde_json::to_string(&saved)
                .unwrap()
                .contains("synthetic-life-client-token")
        );
        let first = client
            .life_capture_list(
                &CaptureQuery {
                    page_size: 1,
                    ..CaptureQuery::default()
                },
                &options,
            )
            .await
            .unwrap();
        let last = client
            .life_capture_list(
                &CaptureQuery {
                    after: first.next_after.unwrap(),
                    through: Some(first.through),
                    page_size: 1,
                },
                &options,
            )
            .await
            .unwrap();
        assert_eq!(last.through, first.through);
        assert!(last.next_after.is_none());
        assert!(last.items[0].deleted_at.is_some());
        assert!(last.items[0].text.is_empty());
        assert_eq!(count.load(Ordering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn selected_review_uses_the_exact_named_route_and_shared_body() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../../apps/ios/Fixtures/life.json")).unwrap();
        let input: ReviewSaveSelected = serde_json::from_value(serde_json::json!({
            "requestId":"selected-wire", "slotDate":"2026-12-01",
            "sources":[{"id":"capture-1","version":2}],
            "result":{"facts":[{"text":"合成已完成事实","sourceIds":["capture-1"]}],"suggestions":[],"questions":[]}
        })).unwrap();
        let mut expected = fixture["reviewDetails"]
            .as_array()
            .unwrap()
            .iter()
            .find(|value| value["review"]["status"] == "completed")
            .unwrap()
            .clone();
        expected["result"] = serde_json::to_value(&input.result).unwrap();
        expected["proposals"] = serde_json::json!([]);
        let body = serde_json::to_value(&input).unwrap();
        let response = expected.clone();
        let count = Arc::new(AtomicUsize::new(0));
        let observed = count.clone();
        let app = Router::new().route(
            "/v1/life/reviews/selected",
            post(move |headers: HeaderMap, Json(value): Json<Value>| {
                let body = body.clone();
                let response = response.clone();
                let observed = observed.clone();
                async move {
                    assert_eq!(
                        headers["authorization"],
                        "Bearer synthetic-selected-client-token"
                    );
                    assert_eq!(value, body);
                    observed.fetch_add(1, Ordering::SeqCst);
                    Json(response)
                }
            }),
        );
        let (client, server) = start(app).await;
        client.set_bearer(Some(assemble_store::secret::SecretString::new(
            "synthetic-selected-client-token",
        )));
        let cancel = CancellationToken::new();
        let saved = client
            .life_review_save_selected(&input, &RequestOptions::new(&cancel))
            .await
            .unwrap();
        assert_eq!(serde_json::to_value(saved).unwrap(), expected);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn invalid_selected_sources_and_proposals_never_reach_the_server() {
        let count = Arc::new(AtomicUsize::new(0));
        let observed = count.clone();
        let app = Router::new().fallback(move || {
            let observed = observed.clone();
            async move {
                observed.fetch_add(1, Ordering::SeqCst);
                "{}"
            }
        });
        let (client, server) = start(app).await;
        let cancel = CancellationToken::new();
        let options = RequestOptions::new(&cancel);
        let original = serde_json::json!({"requestId":"selected-invalid","slotDate":"2026-12-01","sources":[{"id":"capture-1","version":2}],"result":{"facts":[{"text":"事实","sourceIds":["capture-1"]}],"suggestions":[],"questions":[]}});
        for (pointer, replacement) in [
            ("/sources", serde_json::json!([])),
            (
                "/sources",
                serde_json::json!([{"id":"capture-1","version":2},{"id":"capture-1","version":3}]),
            ),
            (
                "/sources",
                serde_json::json!(vec![serde_json::json!({"id":"capture-1","version":2}); 101]),
            ),
            ("/sources/0/version", serde_json::json!(0)),
            ("/result/facts", serde_json::json!([])),
            (
                "/result/facts/0/sourceIds",
                serde_json::json!(["unselected"]),
            ),
            (
                "/result/suggestions",
                serde_json::json!([{"actionId":"must-not-create","sourceIds":["capture-1"],"action":{"kind":"task","content":{"title":"不得创建","notes":null,"plannedDate":null,"dueAt":null}}}]),
            ),
            ("/slotDate", serde_json::json!("2026-02-30")),
        ] {
            let mut value = original.clone();
            *value.pointer_mut(pointer).unwrap() = replacement;
            let input: ReviewSaveSelected = serde_json::from_value(value).unwrap();
            assert!(matches!(
                client.life_review_save_selected(&input, &options).await,
                Err(ClientError::InvalidRequest)
            ));
        }
        assert_eq!(count.load(Ordering::SeqCst), 0);
        server.abort();
    }

    #[tokio::test]
    async fn invalid_paths_versions_and_cursors_are_rejected_before_any_request() {
        let count = Arc::new(AtomicUsize::new(0));
        let observed = count.clone();
        let app = Router::new().fallback(move || {
            let observed = observed.clone();
            async move {
                observed.fetch_add(1, Ordering::SeqCst);
                "{}"
            }
        });
        let (client, server) = start(app).await;
        let cancel = CancellationToken::new();
        let options = RequestOptions::new(&cancel);
        for id in [
            "",
            ".",
            "..",
            "../capture",
            "capture/1",
            "https://elsewhere.test",
        ] {
            assert!(matches!(
                client.life_capture_get(id, &options).await,
                Err(ClientError::InvalidRequest)
            ));
        }
        assert!(matches!(
            client.life_capture_remove("capture-1", 0, &options).await,
            Err(ClientError::InvalidRequest)
        ));
        for query in [
            CaptureQuery {
                after: -1,
                ..CaptureQuery::default()
            },
            CaptureQuery {
                after: 8,
                through: Some(7),
                ..CaptureQuery::default()
            },
            CaptureQuery {
                page_size: 0,
                ..CaptureQuery::default()
            },
        ] {
            assert!(matches!(
                client.life_capture_list(&query, &options).await,
                Err(ClientError::InvalidRequest)
            ));
        }
        assert_eq!(count.load(Ordering::SeqCst), 0);
        server.abort();
    }

    #[tokio::test]
    async fn oversized_streams_and_malformed_json_do_not_become_partial_business_results() {
        let app = Router::new()
            .route(
                "/v1/life/tasks",
                get(|| async {
                    Body::from_stream(futures_util::stream::iter(
                        (0..9)
                            .map(|_| Ok::<_, std::io::Error>(Bytes::from(vec![b'x'; 1024 * 1024]))),
                    ))
                }),
            )
            .route("/v1/life/reviews", get(|| async { "not-json" }));
        let (client, server) = start(app).await;
        let cancel = CancellationToken::new();
        let options = RequestOptions::new(&cancel);
        assert!(matches!(
            client.life_task_list(&options).await,
            Err(ClientError::InvalidResponse)
        ));
        assert!(matches!(
            client.life_review_list(&options).await,
            Err(ClientError::InvalidResponse)
        ));
        server.abort();
    }
}
