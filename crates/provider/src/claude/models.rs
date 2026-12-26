//! Model listing: bounded, paginated `GET /v1/models` for `list_models` and the
//! model catalog.

use super::*;

/// Largest `GET /models` body read. A larger catalog is an error rather than
/// an unbounded buffer.
pub(super) const MAX_MODELS_BODY: usize = 8 << 20;

/// `limit` requested from `GET /v1/models`; the API accepts 1..=1000 and
/// defaults to 20, which truncated larger catalogs.
pub(super) const MODELS_PAGE_LIMIT: &str = "1000";
/// Most `GET /v1/models` pages followed. A catalog that still reports
/// `has_more` after this many pages is an error rather than a loop.
pub(super) const MAX_MODEL_PAGES: usize = 10;

/// Query parameters for one model-list page.
pub(super) fn model_page_query(after_id: Option<&str>) -> Vec<(&'static str, String)> {
    let mut query = vec![("limit", MODELS_PAGE_LIMIT.to_owned())];
    if let Some(after_id) = after_id {
        query.push(("after_id", after_id.to_owned()));
    }
    query
}

/// Decides whether another model-list page is needed after `page` (1-based).
///
/// `has_more` absent or not `true` ends the list, which keeps single-page
/// Anthropic-compatible endpoints working. Otherwise the cursor is the page's
/// non-empty `last_id`, falling back to the last `data` id. A page that makes
/// no progress (no usable cursor, or a cursor already used) or a list longer
/// than [`MAX_MODEL_PAGES`] is an error: a silently partial catalog is the
/// bug pagination fixes, and a hostile endpoint must not loop the client.
/// `seen` holds the cursors used so far.
pub(super) fn next_model_page(
    body: &[u8],
    page: usize,
    seen: &mut Vec<String>,
) -> Result<Option<String>, &'static str> {
    let value: serde_json::Value =
        serde_json::from_slice(body).map_err(|_| "decode model list: invalid JSON")?;
    if value.get("has_more").and_then(serde_json::Value::as_bool) != Some(true) {
        return Ok(None);
    }
    if page >= MAX_MODEL_PAGES {
        return Err("model list has more pages than the client follows");
    }
    let text = |value: Option<&serde_json::Value>| {
        value
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    };
    let last_data_id = text(
        value
            .get("data")
            .and_then(serde_json::Value::as_array)
            .and_then(|data| data.last())
            .and_then(|model| model.get("id")),
    );
    let cursor = text(value.get("last_id")).or(last_data_id);
    match cursor {
        Some(cursor) if !seen.contains(&cursor) => {
            seen.push(cursor.clone());
            Ok(Some(cursor))
        }
        _ => Err("model list pagination made no progress"),
    }
}

impl Client {
    /// Lists the model ids the endpoint reports at `GET {base}/v1/models`,
    /// following `has_more` pages, sorted and without duplicates.
    ///
    /// One attempt with no retry: the caller is a tool the model can call
    /// again. All pages together are read up to `MAX_MODELS_BODY` bytes and
    /// each must have the shape `{"data":[{"id":…}]}`. Error text is redacted
    /// the same way as `complete`'s.
    pub async fn list_models(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, ProviderError> {
        let ready = match &self.state {
            Ok(ready) => ready,
            Err(error) => return Err(ProviderError::Other(error.clone())),
        };
        self.fetch_models(ready, cancel)
            .await
            .map_err(|error| self.safe_error(error))
    }

    /// On-demand bounded catalog; unlike the legacy ID API, never exposes error bodies.
    pub async fn catalog(
        &self,
        cancel: &CancellationToken,
    ) -> Result<super::super::catalog::ModelCatalog, ProviderError> {
        super::super::catalog::controlled(cancel, async {
            let ready = self
                .state
                .as_ref()
                .map_err(|_| super::super::catalog::failure("model catalog client unavailable"))?;
            let http = super::super::catalog::http()?;
            let mut catalog = super::super::catalog::ModelCatalog::default();
            let mut after_id: Option<String> = None;
            let mut seen: Vec<String> = Vec::new();
            let mut total = 0usize;
            for page in 1.. {
                let bytes = super::super::catalog::read(
                    http.get(crate::service::route(&ready.base_url, &["v1", "models"]))
                        .query(&model_page_query(after_id.as_deref()))
                        .headers(self.authentication_headers()?)
                        .header("Accept", "application/json"),
                )
                .await?;
                total += bytes.len();
                if total > super::super::catalog::MAX_BODY {
                    return Err(super::super::catalog::failure(
                        "model catalog exceeds response size limit",
                    ));
                }
                let parsed = super::super::catalog::parse(&bytes, false)?;
                catalog.models.extend(parsed.models);
                catalog.omitted += parsed.omitted;
                match next_model_page(&bytes, page, &mut seen) {
                    Ok(Some(next)) => after_id = Some(next),
                    Ok(None) => break,
                    Err(message) => return Err(super::super::catalog::failure(message)),
                }
            }
            catalog.models.sort_by(|a, b| a.id.cmp(&b.id));
            catalog.models.dedup_by(|a, b| a.id == b.id);
            super::super::catalog::sanitize(&mut catalog, &[&self.api_key, &self.workspace_id]);
            Ok(catalog)
        })
        .await
    }

    /// Reads every page of `GET /v1/models`, following `has_more` with
    /// `after_id` (see [`next_model_page`] for the loop bounds). The body
    /// budget is shared by all pages.
    async fn fetch_models(
        &self,
        ready: &Ready,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, ProviderError> {
        #[derive(serde::Deserialize)]
        struct ModelList {
            data: Vec<Model>,
        }
        #[derive(serde::Deserialize)]
        struct Model {
            id: String,
        }
        let mut ids: Vec<String> = Vec::new();
        let mut after_id: Option<String> = None;
        let mut seen: Vec<String> = Vec::new();
        let mut total = 0usize;
        for page in 1.. {
            let bytes = self
                .fetch_models_page(ready, cancel, after_id.as_deref(), MAX_MODELS_BODY - total)
                .await?;
            total += bytes.len();
            let list: ModelList = serde_json::from_slice(&bytes)
                .map_err(|error| ProviderError::Other(format!("decode model list: {error}")))?;
            ids.extend(list.data.into_iter().map(|model| model.id));
            match next_model_page(&bytes, page, &mut seen) {
                Ok(Some(next)) => after_id = Some(next),
                Ok(None) => break,
                Err(message) => return Err(ProviderError::Other(message.to_owned())),
            }
        }
        ids.retain(|id| {
            ![&self.api_key, &self.workspace_id]
                .iter()
                .any(|secret| !secret.is_empty() && id.contains(secret.as_str()))
        });
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    /// One bounded `GET /v1/models?limit=…[&after_id=…]`; returns the body,
    /// which may be at most `budget` bytes.
    async fn fetch_models_page(
        &self,
        ready: &Ready,
        cancel: &CancellationToken,
        after_id: Option<&str>,
        budget: usize,
    ) -> Result<Vec<u8>, ProviderError> {
        let send = ready
            .http
            .get(crate::service::route(&ready.base_url, &["v1", "models"]))
            .query(&model_page_query(after_id))
            .headers(self.authentication_headers()?)
            .header("Accept", "application/json")
            .send();
        let response = match with_cancel(cancel, send).await {
            None => return Err(ProviderError::Cancelled),
            Some(Ok(response)) => response,
            Some(Err(error)) => {
                return Err(ProviderError::Other(format!(
                    "send model list request: {}",
                    crate::service::transport_reason(&error)
                )));
            }
        };
        let status = response.status();
        if !status.is_success() {
            let status = status.as_u16();
            let body = read_error_body(response, cancel).await;
            if let ErrorBody::Stopped(error) = body {
                return Err(error);
            }
            let failure = http_error::classify(status, body.bytes());
            return Err(ProviderError::Other(crate::http_error::describe(
                "Claude",
                "model list",
                "",
                MAX_ERROR_BODY,
                failure,
            )));
        }

        let mut body = Box::pin(response.bytes_stream());
        let mut bytes: Vec<u8> = Vec::new();
        loop {
            match with_cancel(cancel, body.try_next()).await {
                None => return Err(ProviderError::Cancelled),
                Some(Ok(Some(chunk))) => bytes.extend_from_slice(&chunk),
                Some(Ok(None)) => break,
                Some(Err(error)) => {
                    return Err(ProviderError::Other(format!(
                        "read model list: {}",
                        crate::service::transport_reason(&error)
                    )));
                }
            }
            if bytes.len() > budget {
                return Err(ProviderError::Other(format!(
                    "model list is larger than {MAX_MODELS_BODY} bytes"
                )));
            }
        }
        Ok(bytes)
    }
}
