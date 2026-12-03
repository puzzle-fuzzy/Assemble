//! 共享文本只经固定设备请求管线读取和条件写入，不向通用工具暴露。
use assemble_protocol::shared_text::{MAX_TEXT_BYTES, SharedText};
use reqwest::Method;

use crate::{Client, ClientError, RequestOptions};

impl Client {
    async fn shared_text_request(
        &self,
        method: Method,
        input: Option<&SharedText>,
        options: &RequestOptions<'_>,
    ) -> Result<SharedText, ClientError> {
        let body = input
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| ClientError::InvalidRequest)?;
        let response = self
            .json_request(method, "/v1/shared-text", vec![], body, options)
            .await?;
        let bytes = crate::media::bounded_body(response, MAX_TEXT_BYTES * 6 + 128, options).await?;
        let value: SharedText =
            serde_json::from_slice(&bytes).map_err(|_| ClientError::InvalidResponse)?;
        if !value.valid() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(value)
    }

    pub async fn shared_text(
        &self,
        options: &RequestOptions<'_>,
    ) -> Result<SharedText, ClientError> {
        self.shared_text_request(Method::GET, None, options).await
    }

    pub async fn put_shared_text(
        &self,
        input: &SharedText,
        options: &RequestOptions<'_>,
    ) -> Result<SharedText, ClientError> {
        if !input.valid() {
            return Err(ClientError::InvalidRequest);
        }
        self.shared_text_request(Method::PUT, Some(input), options)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use assemble_store::secret::SecretString;
    use axum::{Json, Router, extract::State, http::HeaderMap, routing::get};
    use std::sync::Arc;
    use tokio::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    async fn serve(app: Router) -> (Client, CancellationToken, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin =
            crate::ServerOrigin::parse(&format!("http://{}", listener.local_addr().unwrap()))
                .unwrap();
        let stop = CancellationToken::new();
        let until = stop.clone();
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(until.cancelled_owned())
                .await
                .unwrap();
        });
        let client = Client::new(origin).unwrap();
        client.set_bearer(Some(SecretString::new(
            "synthetic-shared-text-device-token",
        )));
        (client, stop, task)
    }

    #[tokio::test]
    async fn fixed_shared_text_paths_keep_auth_and_raw_conditional_payloads() {
        let state = Arc::new(Mutex::new(SharedText::default()));
        let app = Router::new()
            .route(
                "/v1/shared-text",
                get(
                    |State(value): State<Arc<Mutex<SharedText>>>, headers: HeaderMap| async move {
                        assert!(
                            headers["authorization"] == "Bearer synthetic-shared-text-device-token"
                        );
                        Json(value.lock().await.clone())
                    },
                )
                .put(
                    |State(value): State<Arc<Mutex<SharedText>>>,
                     headers: HeaderMap,
                     Json(input): Json<SharedText>| async move {
                        assert!(
                            headers["authorization"] == "Bearer synthetic-shared-text-device-token"
                        );
                        assert_eq!(input.version, 0);
                        let mut saved = value.lock().await;
                        *saved = SharedText {
                            text: input.text,
                            version: 1,
                        };
                        Json(saved.clone())
                    },
                ),
            )
            .with_state(state);
        let (client, stop, task) = serve(app).await;
        let cancel = CancellationToken::new();
        let options = RequestOptions::new(&cancel);
        assert_eq!(
            client.shared_text(&options).await.unwrap(),
            SharedText::default()
        );
        let input = SharedText {
            text: " \r\n原文🙂\0 ".into(),
            version: 0,
        };
        let saved = client.put_shared_text(&input, &options).await.unwrap();
        assert_eq!(
            saved,
            SharedText {
                text: input.text,
                version: 1
            }
        );
        assert_eq!(client.shared_text(&options).await.unwrap(), saved);
        stop.cancel();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn invalid_shared_text_requests_never_send_and_bad_responses_are_rejected() {
        let client =
            Client::new(crate::ServerOrigin::parse("http://127.0.0.1:9").unwrap()).unwrap();
        let cancel = CancellationToken::new();
        let options = RequestOptions::new(&cancel);
        for input in [
            SharedText {
                text: String::new(),
                version: -1,
            },
            SharedText {
                text: "a".repeat(MAX_TEXT_BYTES + 1),
                version: 0,
            },
        ] {
            assert_eq!(
                client.put_shared_text(&input, &options).await.unwrap_err(),
                ClientError::InvalidRequest
            );
        }
        for value in [
            serde_json::json!({"text":"","version":-1}),
            serde_json::json!({"text":"a".repeat(MAX_TEXT_BYTES+1),"version":1}),
            serde_json::json!({"text":"","version":0,"accountId":"other"}),
        ] {
            let app = Router::new().route(
                "/v1/shared-text",
                get(move || {
                    let value = value.clone();
                    async move { Json(value) }
                }),
            );
            let (client, stop, task) = serve(app).await;
            assert_eq!(
                client.shared_text(&options).await.unwrap_err(),
                ClientError::InvalidResponse
            );
            stop.cancel();
            task.await.unwrap();
        }
    }
}
