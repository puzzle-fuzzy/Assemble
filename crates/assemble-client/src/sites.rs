//! 站点操作由服务端逐次检查设备授权；客户端不读取站点预览地址。
use crate::{Client, ClientError, RequestOptions};
use assemble_protocol::sites::{Listing, Publish, Site, VersionHistory, valid_id};
use reqwest::Method;
use serde::de::DeserializeOwned;

const MAX_REPLY_BYTES: usize = 4 * 1024 * 1024;

fn site_id(value: &str) -> Result<&str, ClientError> {
    if valid_id(value) {
        Ok(value)
    } else {
        Err(ClientError::InvalidRequest)
    }
}

impl Client {
    async fn site_json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        payload: Option<serde_json::Value>,
        options: &RequestOptions<'_>,
    ) -> Result<T, ClientError> {
        let response = self
            .json_request(method, path, Vec::new(), payload, options)
            .await?;
        let bytes = crate::media::bounded_body(response, MAX_REPLY_BYTES, options).await?;
        serde_json::from_slice(&bytes).map_err(|_| ClientError::InvalidResponse)
    }

    pub async fn sites(&self, options: &RequestOptions<'_>) -> Result<Listing, ClientError> {
        self.site_json(Method::GET, "/v1/sites", None, options)
            .await
    }

    pub async fn site_versions(
        &self,
        id: &str,
        options: &RequestOptions<'_>,
    ) -> Result<VersionHistory, ClientError> {
        let path = format!("/v1/sites/{}/versions", site_id(id)?);
        self.site_json(Method::GET, &path, None, options).await
    }

    pub async fn site_publish(
        &self,
        id: &str,
        input: &Publish,
        options: &RequestOptions<'_>,
    ) -> Result<Site, ClientError> {
        let path = format!("/v1/sites/{}/publication", site_id(id)?);
        site_id(&input.version_id)?;
        if input.revision == 0 {
            return Err(ClientError::InvalidRequest);
        }
        let payload = serde_json::to_value(input).map_err(|_| ClientError::InvalidRequest)?;
        self.site_json(Method::PUT, &path, Some(payload), options)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::Path,
        routing::{get, put},
    };
    use serde_json::{Value, json};
    use tokio_util::sync::CancellationToken;

    const SITE: &str = "00000000000000000000000000000001";
    const VERSION: &str = "00000000000000000000000000000002";

    #[tokio::test]
    async fn site_client_uses_fixed_typed_routes_and_drops_preview_addresses() {
        let app = Router::new()
            .route("/v1/sites", get(|| async { Json(json!({"configured":true,"sites":[]})) }))
            .route("/v1/sites/{id}/versions", get(|Path(id): Path<String>| async move {
                assert_eq!(id, SITE);
                Json(json!({"versions":[{
                    "id":VERSION,"createdAt":"2026-11-30T00:00:00.000Z","size":21,
                    "fileCount":1,"spa":false,"wasPublished":true,
                    "previewUrl":"https://contents.example/preview/private/"
                }]}))
            }))
            .route("/v1/sites/{id}/publication", put(|Path(id): Path<String>, Json(body): Json<Value>| async move {
                assert_eq!(id, SITE);
                assert_eq!(body, json!({"revision":8,"versionId":VERSION}));
                Json(json!({"id":SITE,"slug":"test-site","revision":9,"liveVersionId":VERSION,"liveUrl":"https://contents.example/sites/test-site/"}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin =
            crate::ServerOrigin::parse(&format!("http://{}", listener.local_addr().unwrap()))
                .unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::new(origin).unwrap();
        let cancel = CancellationToken::new();
        let options = RequestOptions::new(&cancel);

        assert!(client.sites(&options).await.unwrap().configured);
        let history = client.site_versions(SITE, &options).await.unwrap();
        assert_eq!(history.versions[0].id, VERSION);
        assert!(!serde_json::to_string(&history).unwrap().contains("preview"));
        let refused = client
            .site_versions("../management", &options)
            .await
            .unwrap_err();
        assert!(matches!(refused, ClientError::InvalidRequest));
        let result = client
            .site_publish(
                SITE,
                &Publish {
                    revision: 8,
                    version_id: VERSION.into(),
                },
                &options,
            )
            .await
            .unwrap();
        assert_eq!(result.revision, 9);
        assert_eq!(result.live_version_id.as_deref(), Some(VERSION));
        server.abort();
    }
}
