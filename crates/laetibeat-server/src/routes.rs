use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{
    ACCEPT, ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG,
    IF_RANGE, LAST_MODIFIED, RANGE,
};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use laetibeat_domain::{decode_pair, Delivery, SourceInfo, TrackRef};
use serde::Deserialize;
use serde_json::json;

use crate::{error::ApiError, state::AppState};

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/sources", get(sources))
        .route("/v1/search", get(search))
        .route("/v1/tracks/{reference}", get(track))
        .route("/v1/tracks/{reference}/lyrics", get(lyrics))
        .route("/v1/cover/{reference}", get(cover))
        .route("/v1/playback/resolve", post(playback_resolve))
        .route("/v1/stream/{token}", get(stream))
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "service": "laetibeat-server",
        "version": env!("CARGO_PKG_VERSION"),
        "profile": state.config.server.profile,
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
    let source = state.registry.get(&track_ref.source_id).ok_or_else(|| {
        ApiError::not_found(format!("source not configured: {}", track_ref.source_id))
    })?;

    source
        .lyrics(&track_ref.native_id)
        .await
        .map(Json)
        .map_err(ApiError::from_source)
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

    let mut request = state.http.get(&target.url);
    for (name, value) in &target.headers {
        request = request.header(name.as_str(), value.as_str());
    }
    for header in [ACCEPT, RANGE, IF_RANGE] {
        if let Some(value) = headers.get(&header) {
            request = request.header(header, value.clone());
        }
    }

    let upstream = request
        .send()
        .await
        .map_err(|error| ApiError::upstream(format!("upstream stream failed: {error}")))?;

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
