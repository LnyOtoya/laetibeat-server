# Laetibeat Server TODO

> 创建：2026-12-12
> 状态：M1（Subsonic 垂直切片）已通过真实 Navidrome 0.64.2 验证；准备进入 M2。
> 上游项目：`../laetibeat`（Flutter + Rust 客户端，保持不动）

## 1. 项目定位

Laetibeat Server 是一个**远程音源统一服务**：

```text
Flutter / Kotlin Compose / GTK / Qt / Web / CLI
        │ HTTP/JSON + signed stream URL
        ▼
Laetibeat Server
  ├─ /v1/*  内部统一 API
  ├─ /rest/* OpenSubsonic facade（后续）
  └─ stream proxy
        │
        ├─ Navidrome / OpenSubsonic
        ├─ 网易云（laetibeat_netease_host）
        ├─ QQ 音乐（laetibeat_qq_host，能力待补全）
        └─ 洛雪音源（laetibeat_lx，后续接入）
```

### 范围内

- 远程音源：Subsonic/Navidrome、网易云、QQ、洛雪。
- 统一搜索、播放解析、歌词、音源能力声明、结构化错误。
- `PlaybackPlan`：直连优先、代理兜底。
- Embedded profile：独立二进制 + loopback HTTP，由客户端拉起。
- 后续：NAS profile、Docker、OpenSubsonic facade。

### 范围外（至少第一版）

- **client-local 本地歌曲**：手机/电脑本机文件由客户端自己扫描和播放。
- **server-local 本地歌曲**：NAS 音乐目录也暂不做；以后可加 `local` adapter。
- QQ 收藏 / 首页 feed / 最近播放 / scrobble：host 尚未补全，先保留适配器位置。
- 多用户、复杂权限、转码、离线下载：后续里程碑。
- 把 Flutter 客户端改成 HTTP-only：等服务端稳定后再做。

## 2. 核心决策

- [x] 新项目独立仓库，旧项目文件不动。
- [x] 复用 `laetibeat_remote` / `laetibeat_online` / `laetibeat_lx`（已复制到 `crates/`）。
- [x] 服务只做远程；本地歌曲归客户端。
- [x] Embedded 优先：独立二进制 + loopback HTTP；NAS 后置。
- [x] 直连默认 `auto`，服务端始终提供 proxy fallback。
- [x] 内部 API 用 `/v1` JSON；OpenSubsonic 只作为对外兼容层，不污染领域模型。
- [x] 错误结构化：`code` / `message` / `retryable` / `source`。
- [x] QQ 先保留 `OnlineSource` 占位，能力标记为部分支持。
- [x] 不做完整 CLI；只保留 `serve` + `scripts/smoke.sh` + 集成测试。
- [ ] 许可证最终确认：server 核心 MIT；QQ host 保持独立 GPL 进程边界。
- [ ] 单用户 vs 多用户：第一版单用户，schema 以后加 `user_id`。

## 3. 当前骨架

```text
crates/
  laetibeat-domain/     # 纯类型、错误、TrackRef、PlaybackPlan、MusicSource trait
  laetibeat-sources/    # Subsonic / Online(Netease, QQ placeholder) / LX placeholder
  laetibeat-service/    # SourceRegistry、聚合搜索、PlaybackService、stream token
  laetibeat-server/     # axum：/v1/health /v1/sources /v1/search /v1/tracks /v1/playback /v1/stream
  laetibeat_remote/     # 从旧项目复制（OpenSubsonic client）
  laetibeat_online/     # 从旧项目复制（host HTTP client）
  laetibeat_lx/         # 从旧项目复制（QuickJS host，待接入）
```

已实现：

- [x] TOML 配置 + 环境变量密钥。
- [x] Bearer token 鉴权（单 token）。
- [x] SourceRegistry + capabilities + status。
- [x] 聚合搜索（按源分组、独立超时、partial）。
- [x] Subsonic 搜索 / 播放 URL / 歌词 / 状态。
- [x] 网易云 / QQ 通过 host 搜索 / 播放 URL / 歌词 / 状态。
- [x] `PlaybackPlan`：direct + proxy + fallback。
- [x] `/v1/stream` 代理，支持 Range / If-Range / HEAD 相关头透传。
- [x] Embedded 启动：loopback + 随机 token + `LAETIBEAT_SERVER_LISTEN`。
- [x] 父进程 watchdog（`LAETIBEAT_SERVER_PARENT_PID`）。
- [x] `scripts/smoke.sh`。

## 4. 里程碑

### M1：Subsonic 垂直切片（当前）

- [x] 用真实 Navidrome 验证 `/v1/search`、`/v1/playback/resolve`、`/v1/stream`。
- [x] 验证 Range 拖动和 `ffprobe`。
- [x] 补 `track` 详情（`getSong`，Subsonic 已实现）。
- [x] 补封面代理 `/v1/cover/{ref}`，不要把带凭据的上游 URL 给客户端。
- [x] Subsonic 搜索分页（`search3_page` + offset）。
- [x] 聚合搜索的 partial / source filter 单元测试。
- [x] 验证 direct / proxy 策略：局域网 HTTP Navidrome 直连 `enforce_https=false`；`delivery=proxy` 不返回直链。
- [ ] 封面代理目前要求 Bearer；图片加载器不方便设置 header，后续加短期签名 URL。
- [ ] 给 `laetibeat_remote` 的全局 client 注册表加一层 server 侧生命周期管理。

M1 验证记录（2026-12-12）：

- Navidrome `0.64.2`，OpenSubsonic 开启，token 鉴权。
- `/v1/sources` 返回 `online=true / authenticated=true`。
- `/v1/search` 中文关键词可返回 songs/albums；offset 分页生效。
- `/v1/tracks/{ref}`、`/v1/tracks/{ref}/lyrics` 返回正常。
- `/v1/cover/{ref}` 返回 JPEG，300x300，`private, max-age=3600`；无 Bearer 返回 401。
- `/v1/stream/{token}`：HEAD 200，Range 206，`ffprobe` 识别 FLAC / 288s / 34MB。
- `delivery=auto|direct` 返回 direct + proxy；`delivery=proxy` 省略 direct 直链。
- 直链和代理流均支持 Range。

### M2：网易云 host + 代理

- [x] 用 `laetibeat_netease_host` 跑通 external host 模式。
- [x] 验证 Referer/UA、试听 `is_preview`、`scrobble_eligible`。
- [x] `/v1/stream` 对上游 403/过期 URL 重解析一次（token 原地刷新 + mock upstream 集成测试）。
- [x] 支持 managed host：server 拉起 host、读 listen 行、健康检查、退出回收。
- [x] 默认 320k 验证：非 VIP 返回 320k 全曲；VIP 无 Cookie 时返回 128k 试听。
- [ ] per-source 音质覆盖。
- [ ] managed host 异常退出自动重启（当前只启动一次，status 会变 offline）。
- [ ] 在线源 `track` 详情：host 没有 song detail 端点，当前返回 501。
- [ ] 网易云登录 / 扫码：无 Cookie 时 VIP 曲目只能是试听。

M2 验证记录（2026-12-12）：

- `laetibeat_netease_host` external 模式，`has_cookie=false`，health OK。
- `/v1/sources`：`online=true / authenticated=false`。
- `/v1/search?q=周杰伦`：返回歌曲，`reference` 可解析。
- 非 VIP `5257138`：320k MP3 全曲，13MB / 319s，`is_preview=false`，`scrobble_eligible=true`。
- VIP `509781655`：128k MP3 试听，`is_preview=true`，`scrobble_eligible=false`。
- `PlaybackPlan`：direct headers 带 Referer/UA，`enforce_https=true`，`requires_local_proxy=true`。
- `delivery=proxy`：省略 direct，只返回 `/v1/stream`。
- 代理流 Range 206；`ffprobe` 识别 MP3 320k；直链需使用完整 UA/Referer，UA 缩短会导致响应截断。
- 歌词接口返回 LRC；封面 URL 可直接访问。
- managed host：配置 `binary` + `data_dir`，server 自动拉起 host，随机端口、自动 token、health 通过后挂到 source。
- `/v1/health` 返回 `managed_hosts=1`；搜索/解析/代理流都走 managed host。
- 对 server 发送 SIGTERM 后，server 正常退出 0，host 子进程被回收。
- host 二进制缺失时只 warn 并跳过该 source，server 仍可启动。

### M3：洛雪 fallback

- [ ] `LxSource` 接入 `laetibeat_lx` 的 QuickJS runtime。
- [ ] 专用阻塞线程池，避免阻塞 tokio worker。
- [ ] 脚本导入 / 启用 / 优先级 / 失败隔离。
- [ ] fallback 策略：`netease -> lx.wy`，`qq -> lx.tx`。
- [ ] `PlaybackPlan.origin = lx_fallback`，`scrobble_eligible = false`。
- [ ] 认证错误不触发 fallback。
- [ ] 记录 fallback chain 和每一步耗时。

### M4：QQ 补全

- [ ] host 补收藏 / 首页 / 最近播放 / scrobble。
- [ ] `QqSource` 从 `OnlineSource` 别名升级为独立适配器。
- [ ] 更新 capabilities。
- [ ] QQ 直连/代理策略验证（防盗链、header、IP 绑定）。

### M5：配置 / 鉴权 / 缓存 / 观测

- [ ] 配置热加载或至少 `SIGHUP` 重载。
- [ ] Source 凭证加密存储（Cookie / Subsonic secret）。
- [ ] 常量时间 token 比较。
- [ ] 搜索缓存、歌词缓存、封面缓存、negative cache。
- [ ] 单飞（single-flight）与限流/熔断。
- [ ] `tracing` 结构化日志 + request id。
- [ ] `/v1/health` 增加各 source 状态汇总。
- [ ] 错误响应加 `request_id`。

### M6：NAS / Docker

- [ ] `--profile nas`：监听 `0.0.0.0`、强制 token、TLS 反代说明。
- [ ] Dockerfile（Debian slim，非 root，`/data` volume）。
- [ ] docker-compose 示例 + healthcheck。
- [ ] 多架构构建（amd64/arm64）。
- [ ] 数据备份 / 迁移说明。
- [ ] OpenSubsonic facade 的 stream 始终走代理。

### M7：OpenSubsonic facade

- [ ] `ping` / `getLicense` / `getMusicFolders`。
- [ ] `getArtists` / `getArtist` / `getAlbum` / `getSong`。
- [ ] `search3` / `getAlbumList2` / `getRandomSongs`。
- [ ] `stream` / `download` / `getCoverArt`。
- [ ] `getLyrics` / `getLyricsBySongId`。
- [ ] `getPlaylists` / `getPlaylist` / `createPlaylist` / `updatePlaylist`。
- [ ] `star` / `unstar` / `getStarred2` / `scrobble`。
- [ ] Subsonic token auth + API key；密码加密存储。
- [ ] JSON 优先，XML 后置。
- [ ] 用 Feishin / Symfonium / substreamer 做兼容测试。
- [ ] 明确限制：在线源没有全库索引，只暴露虚拟库/收藏/歌单。

### M8：客户端接入

- [ ] Flutter 引入 `LaetibeatApi` 抽象，先做 `HttpApi`。
- [ ] 搜索 / 播放解析 / 歌词切到 HTTP。
- [ ] 删除 Dart 侧音质阶梯、LX fallback、HTTPS 代理。
- [ ] 保留 FRB 给设备本地扫描/播放。
- [ ] Kotlin Compose / 其他客户端用 OpenAPI 生成客户端。
- [ ] 统一错误码到本地化文案的映射。
- [ ] 播放事件 `/v1/events/play` + scrobble outbox。

## 5. API 约定（当前）

### 端点

```text
GET  /v1/health
GET  /v1/sources
GET  /v1/search?q=&sources=&limit=&offset=
GET  /v1/tracks/{reference}
GET  /v1/tracks/{reference}/lyrics
POST /v1/playback/resolve
GET  /v1/stream/{token}
```

### TrackRef

- 服务端配置的 `source_id` + 平台 `native_id`。
- 对外是 base64url 不透明字符串，`TrackSummary.reference` 直接可用于 resolve。
- 不使用 base_url 作为实例 id。

### 错误

```json
{
  "error": {
    "code": "source_auth_required",
    "message": "...",
    "retryable": false,
    "source": "netease-default"
  }
}
```

客户端应根据 `code` 本地化；`message` 只作为调试兜底。

### PlaybackPlan

- 服务端始终返回 `proxy`。
- `direct` 仅在 adapter 判断 `direct_safe` 时返回。
- `preferred` + `fallback` 给客户端明确的尝试顺序。
- `origin`、`is_preview`、`scrobble_eligible` 用于 UI 和统计。

## 6. 已知 TODO / FIXME

- [x] 配置层校验 source id：非空、唯一、不含 NUL。
- [ ] `TrackRef` 编码仍假设平台 native_id 不含 NUL；编码前可再校验一次。
- [ ] `SourceError` 的 `request_id`、`details` 还没有。
- [x] `Auth` 已改为 constant-time 比较。
- [ ] `Auth` 仍只有单 token，没有用户/API key 模型。
- [ ] stream token 存在内存，重启失效；后续改 HMAC 或 SQLite。
- [ ] `/v1/stream` 目前没有并发上限、超时和访问日志脱敏。
- [x] 上游 403/过期 URL 自动重解析一次（`StreamTokenStore::replace` + `/v1/stream` 重试）。
- [ ] Subsonic 歌词缓存未补；封面代理和搜索 offset 已补。
- [ ] 封面代理目前要求 Bearer；后续改成短期签名 URL，方便 `<img>` / 原生图片加载器。
- [ ] `direct` 播放 URL 可能包含上游凭据（如 Navidrome `u/t/s`）；客户端必须按 secret 处理，不能写日志；`delivery=proxy` 已省略 direct。
- [ ] 在线源 direct 必须使用 `PlaybackPlan.direct.headers` 的完整 UA/Referer；实测缩短 UA 会导致响应截断。
- [ ] 在线源 `track` 详情仍为 501；需要 host 增加 song detail 端点，或 adapter 缓存搜索结果。
- [ ] 网易云未登录时 VIP 曲目是试听；需要扫码/Cookie 登录后才能播完整音源。
- [ ] Online 搜索一次发三个请求（song/album/playlist），后续可并行或合并 host 端点。
- [ ] `OnlineSource::status` 依赖 host 的 `platform_statuses`；host 不可用时返回 offline。
- [ ] `laetibeat_remote` 使用全局注册表，config reload 后会残留旧 client。
- [ ] `laetibeat_lx` 已复制但未接入；QuickJS 线程模型需要专门验证。
- [ ] 已有 `/v1/stream` 403 mock upstream 集成测试；仍需更多 adapter/host 契约测试。
- [ ] 没有 OpenAPI 文档。
- [ ] 没有 Dockerfile / CI。
- [ ] 没有 LICENSE / THIRD_PARTY_NOTICES（发布前必须补）。

## 7. 测试策略

- `cargo test --workspace`：domain 的 TrackRef 编解码、config 解析。
- `cargo clippy --workspace --all-targets`。
- `scripts/smoke.sh`：真实 Navidrome / host 的端到端冒烟。
- 后续：
  - `wiremock` 模拟 host / Subsonic。
  - 失败注入：401 / 403 / 429 / 500 / timeout / 过期 URL。
  - stream Range 测试。
  - OpenSubsonic facade golden response。
  - 真实客户端兼容矩阵。

## 8. 待确认

- [ ] NAS profile 的鉴权形式：单 token、用户名密码、还是 OpenSubsonic auth？
- [ ] 多用户是否在 M5 之前引入？
- [ ] server-local（NAS 音乐目录）什么时候做？
- [ ] QQ host 的 GPL 组件如何分发：独立镜像 / 可选二进制 / 整体 GPL？
- [ ] OpenSubsonic facade 第一版支持哪些客户端？
- [ ] 是否需要在 M2 就做 managed host，还是先 external？

## 9. 变更记录

- 2026-12-12：创建仓库骨架；复制三个 MIT crate；实现 domain/sources/service/server 最小链路；添加配置示例、smoke 脚本和本 TODO。
- 2026-12-12：M1 代码闭环：Subsonic `search3_page` 分页、`get_song` 单曲详情、`/v1/cover/{ref}` 封面代理；补 domain / service / remote 单元测试。
- 2026-12-12：安全/配置加固：source id 唯一/非空/无 NUL 校验；Bearer token 改为 constant-time 比较；补 auth/config 单元测试。
- 2026-12-12：M1 通过真实 Navidrome 0.64.2 验证（搜索/详情/歌词/封面/HEAD/Range/FLAC/direct+proxy）。修复：Subsonic 局域网 HTTP 直连不再强制 HTTPS；`delivery=proxy` 不再返回带凭据的直链。
- 2026-12-12：补 playback policy 单元测试：`delivery=proxy` 省略 direct；`auto` 使用 adapter 的 `enforce_https`。
- 2026-12-12：M2 external host 验证：网易云非 VIP 320k 全曲、VIP 128k 试听、LRC 歌词、代理 Range、direct 完整 headers。记录：直链必须使用完整 UA/Referer。
- 2026-12-12：`/v1/stream` 增加上游 401/403/410 自动重解析一次；`StreamTarget` 记录 source/native/quality；补 mock upstream 集成测试。
- 2026-12-12：M2 managed host：`host.rs` 负责 spawn、读取 listen 行、health check、parent watchdog、SIGTERM 回收；`/v1/health` 暴露 `managed_hosts`；config 支持 `binary` + `data_dir`。真实网易云 host 验证通过，server 退出后 host 进程被回收。
