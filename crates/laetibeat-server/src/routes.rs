use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::header::{
    ACCEPT, ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG,
    IF_RANGE, LAST_MODIFIED, RANGE,
};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use laetibeat_domain::{decode_pair, Delivery, LyricDocument, SourceInfo, TrackRef};
use laetibeat_service::{CoverService, LyricsService, StreamTarget};
use laetibeat_sources::{LxScriptInfo, LxSearchResponse, LxSource};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

use crate::{error::ApiError, state::AppState};

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/sources", get(sources))
        .route("/v1/search", get(search))
        .route("/v1/tracks/{reference}", get(track))
        .route(
            "/v1/tracks/{reference}/lyrics",
            get(lyrics).post(lyrics_with_metadata),
        )
        .route("/v1/tracks/{reference}/cover", post(cover_with_metadata))
        .route("/v1/cover/{reference}", get(cover))
        .route("/v1/playback/resolve", post(playback_resolve))
        .route("/v1/stream/{token}", get(stream))
        .route(
            "/v1/sources/{source_id}/lx/scripts",
            get(lx_list_scripts).post(lx_import_script),
        )
        .route(
            "/v1/sources/{source_id}/lx/scripts/{script_id}",
            patch(lx_update_script).delete(lx_delete_script),
        )
        .route("/v1/sources/{source_id}/lx/search", get(lx_search))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "service": "laetibeat-server",
        "version": env!("CARGO_PKG_VERSION"),
        "profile": state.config.server.profile,
        "managed_hosts": state.hosts.len(),
    }))
}

async fn sources(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<SourceInfo>>, ApiError> {
    state.auth.check(&headers)?;
    Ok(Json(state.registry.infos().await))
}

#[derive(Debug, Deserialize)]
struct LxUpdateRequest {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    active: Option<bool>,
    #[serde(default)]
    priority: Option<i32>,
}

fn lx_source(state: &AppState, source_id: &str) -> Result<Arc<LxSource>, ApiError> {
    state
        .lx_sources
        .get(source_id)
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("LX source not configured: {source_id}")))
}

async fn lx_list_scripts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(source_id): Path<String>,
) -> Result<Json<Vec<LxScriptInfo>>, ApiError> {
    state.auth.check(&headers)?;
    let lx = lx_source(&state, &source_id)?;
    lx.list_scripts()
        .await
        .map(Json)
        .map_err(ApiError::from_source)
}

async fn lx_import_script(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(source_id): Path<String>,
    body: Bytes,
) -> Result<Json<LxScriptInfo>, ApiError> {
    state.auth.check(&headers)?;
    let lx = lx_source(&state, &source_id)?;
    let script = String::from_utf8(body.to_vec())
        .map_err(|_| ApiError::bad_request("LX script must be UTF-8"))?;
    lx.import_script(script)
        .await
        .map(Json)
        .map_err(ApiError::from_source)
}

async fn lx_update_script(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((source_id, script_id)): Path<(String, String)>,
    Json(request): Json<LxUpdateRequest>,
) -> Result<Json<LxScriptInfo>, ApiError> {
    state.auth.check(&headers)?;
    let lx = lx_source(&state, &source_id)?;
    lx.update_script(
        &script_id,
        request.enabled,
        request.active,
        request.priority,
    )
    .await
    .map(Json)
    .map_err(ApiError::from_source)
}

async fn lx_delete_script(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((source_id, script_id)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state.auth.check(&headers)?;
    let lx = lx_source(&state, &source_id)?;
    let removed = lx
        .remove_script(&script_id)
        .await
        .map_err(ApiError::from_source)?;
    Ok(Json(json!({ "removed": removed })))
}

#[derive(Debug, Deserialize)]
struct LxSearchQuery {
    platform: String,
    q: String,
    #[serde(default)]
    page: Option<u32>,
    #[serde(default)]
    limit: Option<u32>,
}

async fn lx_search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(source_id): Path<String>,
    Query(query): Query<LxSearchQuery>,
) -> Result<Json<LxSearchResponse>, ApiError> {
    state.auth.check(&headers)?;
    if query.q.trim().is_empty() {
        return Err(ApiError::bad_request("q must not be empty"));
    }
    let lx = lx_source(&state, &source_id)?;
    lx.search_platform(
        &query.platform,
        &query.q,
        query.page.unwrap_or(1),
        query.limit.unwrap_or(20),
    )
    .await
    .map(Json)
    .map_err(ApiError::from_source)
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    sources: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    offset: Option<u32>,
}

async fn search(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> Result<Json<laetibeat_domain::SearchResponse>, ApiError> {
    state.auth.check(&headers)?;

    let q = query.q.unwrap_or_default();
    let q = q.trim();
    if q.is_empty() {
        return Err(ApiError::bad_request("q is required"));
    }

    let source_ids = query.sources.as_deref().map(|raw| {
        raw.split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    });
    let limit = query.limit.unwrap_or(20).clamp(1, 50);
    let offset = query.offset.unwrap_or(0);

    Ok(Json(
        state.registry.search(q, source_ids, limit, offset).await,
    ))
}

async fn track(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(reference): Path<String>,
) -> Result<Json<laetibeat_domain::TrackSummary>, ApiError> {
    state.auth.check(&headers)?;
    let track_ref = parse_track_ref(&reference)?;
    let source = state.registry.get(&track_ref.source_id).ok_or_else(|| {
        ApiError::not_found(format!("source not configured: {}", track_ref.source_id))
    })?;

    source
        .track(&track_ref.native_id)
        .await
        .map(Json)
        .map_err(ApiError::from_source)
}

async fn lyrics(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(reference): Path<String>,
) -> Result<Json<laetibeat_domain::LyricDocument>, ApiError> {
    state.auth.check(&headers)?;
    let track_ref = parse_track_ref(&reference)?;

    LyricsService::get(&state.registry, &track_ref, None)
        .await
        .map(Json)
        .map_err(ApiError::from_source)
}

#[derive(Debug, Deserialize)]
struct LyricsRequest {
    #[serde(default)]
    metadata: Option<laetibeat_domain::TrackMetadata>,
}

async fn lyrics_with_metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(reference): Path<String>,
    Json(request): Json<LyricsRequest>,
) -> Result<Json<LyricDocument>, ApiError> {
    state.auth.check(&headers)?;
    let track_ref = parse_track_ref(&reference)?;
    LyricsService::get(&state.registry, &track_ref, request.metadata.as_ref())
        .await
        .map(Json)
        .map_err(ApiError::from_source)
}

#[derive(Debug, Deserialize)]
struct CoverRequest {
    #[serde(default)]
    metadata: Option<laetibeat_domain::TrackMetadata>,
}

async fn cover_with_metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(reference): Path<String>,
    Json(request): Json<CoverRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state.auth.check(&headers)?;
    let track_ref = parse_track_ref(&reference)?;
    let url = CoverService::resolve_url(&state.registry, &track_ref, request.metadata.as_ref())
        .await
        .map_err(ApiError::from_source)?;
    Ok(Json(json!({ "url": url })))
}

#[derive(Debug, Deserialize)]
struct CoverQuery {
    #[serde(default)]
    size: Option<i32>,
}

/// 封面代理。reference 是 base64url(`source_id\0cover_id`)。
///
/// TODO: 图片加载器不一定能设置 Bearer；后续可以换成短期签名 URL。
async fn cover(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(reference): Path<String>,
    Query(query): Query<CoverQuery>,
) -> Result<Response, ApiError> {
    state.auth.check(&headers)?;
    let (source_id, cover_id) = decode_pair(&reference)
        .map_err(|error| ApiError::bad_request(format!("invalid cover reference: {error}")))?;
    let source = state
        .registry
        .get(&source_id)
        .ok_or_else(|| ApiError::not_found(format!("source not configured: {source_id}")))?;

    let bytes = source
        .cover(&cover_id, query.size)
        .await
        .map_err(ApiError::from_source)?;
    if bytes.is_empty() {
        return Err(ApiError::not_found("cover art is empty"));
    }

    let content_type = image_content_type(&bytes);
    let mut response = Response::new(Body::from(bytes));
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(response)
}

fn image_content_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}

#[derive(Debug, Deserialize)]
struct ResolveRequest {
    track_ref: String,
    #[serde(default)]
    quality: Option<String>,
    /// LX fallback 需要客户端回传搜索结果里的标题/歌手/时长/extra。
    #[serde(default)]
    metadata: Option<laetibeat_domain::TrackMetadata>,
    #[serde(default)]
    delivery: Delivery,
}

async fn playback_resolve(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ResolveRequest>,
) -> Result<Json<laetibeat_domain::PlaybackPlan>, ApiError> {
    state.auth.check(&headers)?;
    let track_ref = parse_track_ref(&request.track_ref)?;

    state
        .playback
        .resolve(
            &state.registry,
            &track_ref,
            request.quality.as_deref(),
            request.metadata.as_ref(),
            request.delivery,
        )
        .await
        .map(Json)
        .map_err(ApiError::from_source)
}

/// 音频代理。token 本身是能力凭证，因此这里不再要求 Bearer。
async fn stream(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let target = state
        .playback
        .tokens()
        .get(&token)
        .ok_or_else(|| ApiError::not_found("stream token not found or expired"))?;

    let mut upstream = fetch_upstream(&state.http, &target, &headers).await?;

    // 上游 URL 可能过期或被防盗链拒绝；重新解析一次，并复用同一个 token。
    if matches!(upstream.status().as_u16(), 401 | 403 | 410) {
        let rejected = upstream.status();
        tracing::info!(%token, %rejected, "upstream stream rejected; refreshing URL");
        drop(upstream);

        let refreshed = state
            .playback
            .refresh(&state.registry, &token, &target)
            .await
            .map_err(ApiError::from_source)?;
        upstream = fetch_upstream(&state.http, &refreshed, &headers).await?;
    }

    proxy_response(upstream)
}

async fn fetch_upstream(
    http: &reqwest::Client,
    target: &StreamTarget,
    headers: &HeaderMap,
) -> Result<reqwest::Response, ApiError> {
    let mut request = http.get(&target.url);
    for (name, value) in &target.headers {
        request = request.header(name.as_str(), value.as_str());
    }
    for header in [ACCEPT, RANGE, IF_RANGE] {
        if let Some(value) = headers.get(&header) {
            request = request.header(header, value.clone());
        }
    }

    request
        .send()
        .await
        .map_err(|error| ApiError::upstream(format!("upstream stream failed: {error}")))
}

fn proxy_response(upstream: reqwest::Response) -> Result<Response, ApiError> {
    let status = upstream.status();
    let mut builder = Response::builder().status(status);
    for header in [
        CONTENT_TYPE,
        CONTENT_LENGTH,
        CONTENT_RANGE,
        ACCEPT_RANGES,
        ETAG,
        LAST_MODIFIED,
        CACHE_CONTROL,
    ] {
        if let Some(value) = upstream.headers().get(&header) {
            builder = builder.header(header, value.clone());
        }
    }

    let body = Body::from_stream(upstream.bytes_stream());
    builder
        .body(body)
        .map_err(|error| ApiError::internal(format!("cannot build stream response: {error}")))
}

fn parse_track_ref(raw: &str) -> Result<TrackRef, ApiError> {
    TrackRef::decode(raw)
        .map_err(|error| ApiError::bad_request(format!("invalid track reference: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use axum::http::{Request, StatusCode};
    use axum::response::IntoResponse;
    use laetibeat_domain::{
        MusicSource, ResolvedAudio, SearchResult, SourceCapabilities, SourceError, SourceKind,
        SourceStatus,
    };
    use laetibeat_service::{PlaybackService, SourceRegistry, StreamTokenStore};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tower::ServiceExt;

    use crate::auth::Auth;
    use crate::config::{AppConfig, ServerConfig};
    use crate::host::HostManager;
    use crate::state::AppState;

    async fn mock_stream(State(counter): State<Arc<AtomicUsize>>) -> Response {
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            return (StatusCode::FORBIDDEN, "expired").into_response();
        }

        let mut response = Response::new(Body::from("audio-bytes"));
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
        response
    }

    struct FakeSource {
        url: String,
    }

    #[async_trait]
    impl MusicSource for FakeSource {
        fn id(&self) -> &str {
            "fake"
        }

        fn name(&self) -> &str {
            "Fake"
        }

        fn kind(&self) -> SourceKind {
            SourceKind::Netease
        }

        fn capabilities(&self) -> SourceCapabilities {
            SourceCapabilities::default()
        }

        async fn status(&self) -> SourceStatus {
            SourceStatus::online()
        }

        async fn search(
            &self,
            _query: &str,
            _limit: u32,
            _offset: u32,
        ) -> Result<SearchResult, SourceError> {
            Ok(SearchResult::default())
        }

        async fn resolve(
            &self,
            _native_id: &str,
            _quality: Option<&str>,
        ) -> Result<ResolvedAudio, SourceError> {
            Ok(ResolvedAudio {
                url: self.url.clone(),
                direct_safe: false,
                enforce_https: false,
                seekable: true,
                scrobble_eligible: true,
                ..Default::default()
            })
        }
    }

    #[tokio::test]
    async fn stream_retries_after_upstream_403() {
        let counter = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mock = Router::new()
            .route("/stream", get(mock_stream))
            .with_state(counter.clone());
        tokio::spawn(async move {
            axum::serve(listener, mock).await.unwrap();
        });

        let registry = Arc::new(SourceRegistry::new(vec![Arc::new(FakeSource {
            url: format!("http://{addr}/stream"),
        })]));
        let playback = Arc::new(PlaybackService::new(StreamTokenStore::new(), "320k"));
        let plan = playback
            .resolve(
                &registry,
                &TrackRef::new("fake", "1"),
                None,
                None,
                Delivery::Proxy,
            )
            .await
            .unwrap();
        let token = plan
            .proxy
            .as_ref()
            .unwrap()
            .url
            .trim_start_matches("/v1/stream/")
            .to_string();

        let config = AppConfig {
            server: ServerConfig::default(),
            sources: Vec::new(),
        };
        let state = AppState {
            registry,
            playback,
            auth: Auth::new(None),
            config: Arc::new(config),
            http: reqwest::Client::new(),
            hosts: HostManager::new(),
            lx_sources: Arc::new(std::collections::HashMap::new()),
        };
        let app = router(state);

        let request = Request::builder()
            .uri(format!("/v1/stream/{token}"))
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(&body[..], b"audio-bytes");
        assert_eq!(counter.load(Ordering::SeqCst), 2);
    }
}
