//! Sandboxed plugin runtime, `plugin.toml` validation, custom URI scheme
//! (`simstim-plugin://`), Keychain-backed plugin secrets, scoped file/call
//! mutations, CORS-free HTTP proxy, AI completion bridge and lifecycle hooks.

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Local};
use parking_lot::Mutex;
use ring::digest::{digest, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};
use tauri::{http, AppHandle, Emitter, Manager, Runtime, UriSchemeContext, UriSchemeResponder};
use tokio::sync::{oneshot, Semaphore};

use simstim_transcript::{
    demote_section_headings, parse_meta, parse_session, write_atomic, Transcript,
};

use crate::config::{plugin_data_dir, plugins_dir, Config};
use crate::plugins_sdk::{SDK_THEME_CSS, SDK_V1_JS};
use crate::AppState;

const CATALOG_INDEX_URL: &str =
    "https://raw.githubusercontent.com/pgrekovich/simstim/main/plugins/index.json";
const CATALOG_RAW_BASE: &str = "https://raw.githubusercontent.com/pgrekovich/simstim";
const MAX_STORAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_WORKSPACE_FILE_BYTES: usize = 10 * 1024 * 1024;
const MAX_HTTP_RESPONSE_BYTES: usize = 10 * 1024 * 1024;
const MAX_AI_PROMPT_BYTES: usize = 512 * 1024;
const AUDIO_TOKEN_TTL: Duration = Duration::from_secs(5 * 60);
const HOOK_BASE_TIMEOUT: Duration = Duration::from_secs(60);
const HOOK_LONG_OP_TIMEOUT: Duration = Duration::from_secs(600);

pub const RESERVED_PLUGIN_IDS: &[&str] = &["sdk", "audio", "core", "simstim", "system", "p"];
pub const VALID_SLOTS: &[&str] = &["session.tab", "session.drawer", "sidebar.view"];
pub const VALID_HOOKS: &[&str] = &[
    "on_recording_started",
    "on_recording_stopped",
    "on_transcript_ready",
    "on_summary_ready",
];
pub const VALID_SETTING_TYPES: &[&str] = &["string", "number", "boolean", "select", "secret"];
const ALLOWED_WORKSPACE_WRITE_EXTS: &[&str] = &[
    "md", "txt", "json", "csv", "srt", "vtt", "html", "yaml", "yml", "toml",
];
const AUDIO_EXTS: &[&str] = &["wav", "m4a", "aac", "flac"];

/// `{img}` receives only the remote hosts the plugin's `network` permissions
/// allow: an image URL can carry call text out just like a request can.
const PLUGIN_CSP: &str = "default-src 'none'; \
    script-src 'self' simstim-plugin: http://simstim-plugin.localhost 'unsafe-inline' 'wasm-unsafe-eval'; \
    style-src 'self' simstim-plugin: http://simstim-plugin.localhost 'unsafe-inline'; \
    img-src 'self' simstim-plugin: http://simstim-plugin.localhost data: blob:{img}; \
    font-src 'self' simstim-plugin: http://simstim-plugin.localhost data:; \
    media-src 'self' simstim-plugin: http://simstim-plugin.localhost blob:; \
    connect-src 'self' simstim-plugin: http://simstim-plugin.localhost; \
    object-src 'none'; base-uri 'none'; form-action 'none'; \
    frame-ancestors 'self' tauri: http://tauri.localhost http://localhost:* http://127.0.0.1:*;";

fn plugin_csp(permissions: &[String]) -> String {
    let mut img = String::new();
    for perm in permissions {
        match perm.strip_prefix("network:") {
            Some(host) if host != "*" => {
                img.push_str(&format!(" https://{host} http://{host}"));
            }
            None if perm != "network" => {}
            _ => {
                img = " https: http:".to_string();
                break;
            }
        }
    }
    PLUGIN_CSP.replace("{img}", &img)
}

fn default_entry() -> String {
    "index.html".to_string()
}

fn default_action_slot() -> String {
    "session.action".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub min_simstim_version: Option<String>,
    #[serde(default = "default_entry")]
    pub entry: String,
    #[serde(default)]
    pub background_entry: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub views: Vec<PluginViewSpec>,
    #[serde(default)]
    pub actions: Vec<PluginActionSpec>,
    #[serde(default)]
    pub settings: Vec<PluginSettingSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginViewSpec {
    pub id: String,
    pub slot: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginActionSpec {
    pub id: String,
    #[serde(default = "default_action_slot")]
    pub slot: String,
    pub title: String,
    #[serde(default)]
    pub allow_while_recording: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginSelectOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginSettingSpec {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub options: Vec<PluginSelectOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PluginSourceMarker {
    source: String,
    #[serde(default)]
    catalog_version: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstalledPluginInfo {
    pub id: String,
    pub dir_path: String,
    pub enabled: bool,
    pub audio_granted: bool,
    pub is_symlink: bool,
    pub source: String,
    pub manifest: Option<PluginManifest>,
    pub readme: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogFileEntry {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogPluginEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub min_simstim_version: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub views: Vec<PluginViewSpec>,
    #[serde(default)]
    pub actions: Vec<PluginActionSpec>,
    #[serde(default)]
    pub readme: Option<String>,
    #[serde(default)]
    pub commit: Option<String>,
    pub files: Vec<CatalogFileEntry>,
    #[serde(default)]
    pub installed_version: Option<String>,
    #[serde(default)]
    pub compatible: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogIndex {
    pub schema_version: u32,
    pub plugins: Vec<CatalogPluginEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginSettingsOut {
    pub values: BTreeMap<String, Value>,
    pub configured_secrets: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCallData {
    pub path: String,
    pub title: String,
    pub date: String,
    pub duration_secs: Option<u64>,
    pub people: Vec<String>,
    pub frontmatter: BTreeMap<String, String>,
    pub notes: String,
    pub summary: String,
    pub summary_model: Option<String>,
    pub transcript: String,
    pub has_audio: bool,
    pub is_recording: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCallCreateInput {
    pub title: Option<String>,
    pub date: Option<String>,
    pub people: Option<Vec<String>>,
    pub frontmatter: Option<BTreeMap<String, String>>,
    pub notes: Option<String>,
    pub summary: Option<String>,
    pub transcript: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCallPatch {
    pub title: Option<String>,
    pub people: Option<Vec<String>>,
    pub frontmatter: Option<BTreeMap<String, Option<String>>>,
    pub notes: Option<String>,
    pub summary: Option<String>,
    pub summary_model: Option<String>,
    pub transcript: Option<String>,
    pub expected_notes: Option<String>,
    pub expected_summary: Option<String>,
    pub expected_transcript: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginAudioInfo {
    pub format: String,
    pub mime_type: String,
    pub bytes: u64,
    pub sample_rate_hz: u32,
    pub channels: u8,
    pub channel_layout: [&'static str; 2],
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginWorkspaceFileEntry {
    pub rel_path: String,
    pub bytes: u64,
    pub modified_ms: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginMultipartAudio {
    pub path: String,
    pub field_name: Option<String>,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginHttpRequest {
    pub method: Option<String>,
    pub headers: Option<HashMap<String, String>>,
    pub body: Option<String>,
    pub body_encoding: Option<String>,
    pub body_from_call_audio: Option<String>,
    pub multipart_call_audio: Option<PluginMultipartAudio>,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginHttpResponse {
    pub status: u16,
    pub ok: bool,
    pub headers: HashMap<String, String>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginAiCompletion {
    pub text: String,
    pub model_label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionUpdatedPayload {
    pub path: String,
    pub fields: Vec<String>,
    pub source_plugin_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginHookEventPayload {
    pub delivery_id: Option<String>,
    pub plugin_ids: Vec<String>,
    pub hook: String,
    pub path: String,
}

struct AudioCapabilityToken {
    plugin_id: String,
    audio_path: PathBuf,
    mime_type: &'static str,
    expires_at: Instant,
}

pub struct PluginState {
    audio_tokens: Mutex<HashMap<String, AudioCapabilityToken>>,
    ai_semaphore: Semaphore,
    /// Running AI completions and audio uploads. Either extends the
    /// `on_transcript_ready` deadline: both routinely outlast a minute.
    active_long_ops: Mutex<usize>,
    pending_hooks: Mutex<HashMap<String, oneshot::Sender<()>>>,
    workspace_gates: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
    storage_gate: Mutex<()>,
}

impl Default for PluginState {
    fn default() -> Self {
        Self {
            audio_tokens: Mutex::new(HashMap::new()),
            ai_semaphore: Semaphore::new(1),
            active_long_ops: Mutex::new(0),
            pending_hooks: Mutex::new(HashMap::new()),
            workspace_gates: Mutex::new(HashMap::new()),
            storage_gate: Mutex::new(()),
        }
    }
}

struct LongOpGuard<'a>(&'a Mutex<usize>);

impl Drop for LongOpGuard<'_> {
    fn drop(&mut self) {
        *self.0.lock() -= 1;
    }
}

impl PluginState {
    fn workspace_gate(&self, path: &Path) -> Arc<Mutex<()>> {
        let mut map = self.workspace_gates.lock();
        map.retain(|_, arc| Arc::strong_count(arc) > 1);
        map.entry(path.to_path_buf())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    fn begin_long_op(&self) -> LongOpGuard<'_> {
        *self.active_long_ops.lock() += 1;
        LongOpGuard(&self.active_long_ops)
    }

    fn revoke_plugin_tokens(&self, plugin_id: &str) {
        self.audio_tokens
            .lock()
            .retain(|_, tok| tok.plugin_id != plugin_id);
    }
}

// ---------------------------------------------------------------------------
// Manifest & permission validation
// ---------------------------------------------------------------------------

pub fn is_valid_slug(id: &str) -> bool {
    if !(2..=48).contains(&id.len()) {
        return false;
    }
    if id.starts_with('-') || id.ends_with('-') || id.contains("--") {
        return false;
    }
    id.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn validate_permission_token(perm: &str) -> Result<()> {
    match perm {
        "calls:read" | "calls:write" | "audio:read" | "live:read" | "workspace:read"
        | "workspace:write" | "loops:read" | "loops:write" | "ai:complete" | "secrets"
        | "network" => Ok(()),
        _ => {
            let Some(host_pattern) = perm.strip_prefix("network:") else {
                return Err(anyhow!("unknown permission '{perm}'"));
            };
            // Strict characters: the pattern is also written into the CSP.
            let host = host_pattern.strip_prefix("*.").unwrap_or(host_pattern);
            if host_pattern != "*"
                && (host.is_empty()
                    || host.len() > 253
                    || !host
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']')))
            {
                return Err(anyhow!("invalid network permission pattern '{perm}'"));
            }
            Ok(())
        }
    }
}

fn validate_relative_html_path(plugin_dir: &Path, rel: &str, field: &str) -> Result<()> {
    if rel.is_empty() || Path::new(rel).is_absolute() {
        return Err(anyhow!("{field} must be a relative path inside the plugin folder"));
    }
    let rel_path = Path::new(rel);
    if rel_path.extension().and_then(|e| e.to_str()) != Some("html") {
        return Err(anyhow!("{field} must point to an .html file"));
    }
    for comp in rel_path.components() {
        match comp {
            Component::Normal(s) => {
                if s.to_string_lossy().starts_with('.') {
                    return Err(anyhow!("{field} must not reference hidden paths"));
                }
            }
            _ => return Err(anyhow!("{field} must not contain '..' or root prefixes")),
        }
    }
    let canonical_dir = std::fs::canonicalize(plugin_dir)
        .with_context(|| format!("canonicalizing {}", plugin_dir.display()))?;
    let target = plugin_dir.join(rel_path);
    if !target.is_file() {
        return Err(anyhow!("{field} '{}' does not exist", rel));
    }
    let canonical_target = std::fs::canonicalize(&target)?;
    if !canonical_target.starts_with(&canonical_dir) {
        return Err(anyhow!("{field} escapes the plugin folder"));
    }
    Ok(())
}

pub fn validate_manifest(manifest: &PluginManifest, expected_dir_name: &str, plugin_dir: &Path) -> Result<()> {
    if manifest.schema_version != 1 {
        return Err(anyhow!(
            "unsupported schema_version {} (expected 1)",
            manifest.schema_version
        ));
    }
    if !is_valid_slug(&manifest.id) {
        return Err(anyhow!(
            "invalid plugin id '{}': expected lowercase ASCII letters, digits and hyphens (2..=48 chars)",
            manifest.id
        ));
    }
    if RESERVED_PLUGIN_IDS.contains(&manifest.id.as_str()) {
        return Err(anyhow!("plugin id '{}' is reserved", manifest.id));
    }
    if manifest.id != expected_dir_name {
        return Err(anyhow!(
            "plugin id '{}' must match folder name '{}'",
            manifest.id,
            expected_dir_name
        ));
    }
    if manifest.name.trim().is_empty() || manifest.name.len() > 80 {
        return Err(anyhow!("plugin name must be 1..=80 characters"));
    }
    semver::Version::parse(&manifest.version)
        .with_context(|| format!("invalid semver version '{}'", manifest.version))?;
    if let Some(min_ver) = &manifest.min_simstim_version {
        semver::Version::parse(min_ver)
            .with_context(|| format!("invalid min_simstim_version '{min_ver}'"))?;
    }
    if manifest.description.trim().is_empty() || manifest.description.len() > 400 {
        return Err(anyhow!("plugin description must be 1..=400 characters"));
    }
    if manifest.author.trim().is_empty() || manifest.author.len() > 120 {
        return Err(anyhow!("plugin author must be 1..=120 characters"));
    }

    validate_relative_html_path(plugin_dir, &manifest.entry, "entry")?;
    if let Some(bg) = &manifest.background_entry {
        validate_relative_html_path(plugin_dir, bg, "background_entry")?;
    }

    let mut perms = HashSet::new();
    for perm in &manifest.permissions {
        validate_permission_token(perm)?;
        perms.insert(perm.as_str());
    }

    for hook in &manifest.hooks {
        if !VALID_HOOKS.contains(&hook.as_str()) {
            return Err(anyhow!("unknown hook '{hook}'"));
        }
        match hook.as_str() {
            "on_transcript_ready" | "on_summary_ready" if !perms.contains("calls:read") => {
                return Err(anyhow!("hook '{hook}' requires 'calls:read' permission"));
            }
            "on_recording_started" | "on_recording_stopped"
                if !perms.contains("live:read") && !perms.contains("calls:read") =>
            {
                return Err(anyhow!(
                    "hook '{hook}' requires 'live:read' or 'calls:read' permission"
                ));
            }
            _ => {}
        }
    }

    let mut view_ids = HashSet::new();
    for view in &manifest.views {
        if !is_valid_slug(&view.id) {
            return Err(anyhow!("invalid view id '{}'", view.id));
        }
        if !view_ids.insert(view.id.as_str()) {
            return Err(anyhow!("duplicate view id '{}'", view.id));
        }
        if !VALID_SLOTS.contains(&view.slot.as_str()) {
            return Err(anyhow!("invalid view slot '{}'", view.slot));
        }
        if view.title.trim().is_empty() || view.title.len() > 48 {
            return Err(anyhow!("view '{}' title must be 1..=48 characters", view.id));
        }
    }

    let mut action_ids = HashSet::new();
    for action in &manifest.actions {
        if !is_valid_slug(&action.id) {
            return Err(anyhow!("invalid action id '{}'", action.id));
        }
        if !action_ids.insert(action.id.as_str()) {
            return Err(anyhow!("duplicate action id '{}'", action.id));
        }
        if action.slot != "session.action" {
            return Err(anyhow!(
                "invalid action slot '{}' (expected 'session.action')",
                action.slot
            ));
        }
        if action.title.trim().is_empty() || action.title.len() > 64 {
            return Err(anyhow!("action '{}' title must be 1..=64 characters", action.id));
        }
    }

    let mut setting_keys = HashSet::new();
    for setting in &manifest.settings {
        if setting.key.is_empty()
            || setting.key.len() > 64
            || !setting
                .key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(anyhow!("invalid setting key '{}'", setting.key));
        }
        if !setting_keys.insert(setting.key.as_str()) {
            return Err(anyhow!("duplicate setting key '{}'", setting.key));
        }
        if !VALID_SETTING_TYPES.contains(&setting.kind.as_str()) {
            return Err(anyhow!("invalid setting type '{}'", setting.kind));
        }
        if setting.kind == "secret" && !perms.contains("secrets") {
            return Err(anyhow!(
                "secret setting '{}' requires 'secrets' in permissions",
                setting.key
            ));
        }
        if setting.kind == "select" && setting.options.is_empty() {
            return Err(anyhow!(
                "select setting '{}' must define at least one option",
                setting.key
            ));
        }
    }

    Ok(())
}

pub fn check_host_version_compatible(
    min_simstim_version: Option<&str>,
    current_version: &semver::Version,
) -> bool {
    let Some(min_raw) = min_simstim_version else {
        return true;
    };
    let Ok(min_ver) = semver::Version::parse(min_raw) else {
        return false;
    };
    current_version >= &min_ver
}

pub fn network_permission_allows_url(permissions: &[String], url: &reqwest::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host_lower = host.to_ascii_lowercase();
    let host_port = match url.port() {
        Some(port) => format!("{host_lower}:{port}"),
        None => host_lower.clone(),
    };

    for perm in permissions {
        if perm == "network" {
            return true;
        }
        if let Some(pattern) = perm.strip_prefix("network:") {
            let pat = pattern.to_ascii_lowercase();
            if pat == "*" || pat == host_lower || pat == host_port {
                return true;
            }
            if let Some(suffix) = pat.strip_prefix("*.") {
                if host_lower.ends_with(&format!(".{suffix}")) {
                    return true;
                }
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Custom URI scheme: simstim-plugin://
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum PluginUriTarget {
    Sdk(String),
    Audio(String),
    PluginAsset { plugin_id: String, rel_path: String },
}

pub fn parse_plugin_uri(uri: &http::Uri) -> Option<PluginUriTarget> {
    let host = uri.host().unwrap_or("");
    let raw_path = uri.path().trim_start_matches('/');

    if host == "sdk" {
        if raw_path.is_empty() {
            return None;
        }
        return Some(PluginUriTarget::Sdk(raw_path.to_string()));
    }
    if host == "audio" {
        if raw_path.is_empty() || raw_path.contains('/') {
            return None;
        }
        return Some(PluginUriTarget::Audio(raw_path.to_string()));
    }
    if host.is_empty() || host == "localhost" || host == "simstim-plugin.localhost" {
        if let Some(sdk_file) = raw_path.strip_prefix("sdk/") {
            if !sdk_file.is_empty() {
                return Some(PluginUriTarget::Sdk(sdk_file.to_string()));
            }
            return None;
        }
        if let Some(token) = raw_path.strip_prefix("audio/") {
            if !token.is_empty() && !token.contains('/') {
                return Some(PluginUriTarget::Audio(token.to_string()));
            }
            return None;
        }
        if let Some(rest) = raw_path.strip_prefix("p/") {
            let (plugin_id, rel) = rest.split_once('/').unwrap_or((rest, "index.html"));
            if is_valid_slug(plugin_id) && !RESERVED_PLUGIN_IDS.contains(&plugin_id) {
                let rel_path = if rel.is_empty() { "index.html" } else { rel };
                return Some(PluginUriTarget::PluginAsset {
                    plugin_id: plugin_id.to_string(),
                    rel_path: rel_path.to_string(),
                });
            }
        }
        return None;
    }

    if is_valid_slug(host) && !RESERVED_PLUGIN_IDS.contains(&host) {
        let rel_path = if raw_path.is_empty() {
            "index.html"
        } else {
            raw_path
        };
        return Some(PluginUriTarget::PluginAsset {
            plugin_id: host.to_string(),
            rel_path: rel_path.to_string(),
        });
    }

    None
}

fn content_type_for_path(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        "txt" | "md" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn build_plugin_response(
    status: http::StatusCode,
    content_type: &str,
    body: Vec<u8>,
    extra_headers: &[(&str, String)],
) -> http::Response<Vec<u8>> {
    let mut builder = http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, content_type)
        .header(http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(http::header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, OPTIONS")
        .header(http::header::ACCESS_CONTROL_ALLOW_HEADERS, "*")
        .header(http::header::CACHE_CONTROL, "no-store")
        .header("Content-Security-Policy", plugin_csp(&[]));
    for (k, v) in extra_headers {
        builder = builder.header(*k, v.as_str());
    }
    builder.body(body).unwrap_or_else(|_| {
        http::Response::builder()
            .status(http::StatusCode::INTERNAL_SERVER_ERROR)
            .body(Vec::new())
            .unwrap()
    })
}

pub fn handle_uri_scheme<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: http::Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    if ctx.webview_label() == "banner" {
        responder.respond(build_plugin_response(
            http::StatusCode::FORBIDDEN,
            "text/plain; charset=utf-8",
            b"plugins disabled in banner".to_vec(),
            &[],
        ));
        return;
    }

    if request.method() == http::Method::OPTIONS {
        responder.respond(build_plugin_response(
            http::StatusCode::NO_CONTENT,
            "text/plain; charset=utf-8",
            Vec::new(),
            &[],
        ));
        return;
    }

    let app = ctx.app_handle().clone();
    let uri = request.uri().clone();
    let range_header = request
        .headers()
        .get(http::header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    tauri::async_runtime::spawn_blocking(move || {
        let response = serve_plugin_uri_blocking(&app, &uri, range_header.as_deref());
        responder.respond(response);
    });
}

fn serve_plugin_uri_blocking<R: Runtime>(
    app: &AppHandle<R>,
    uri: &http::Uri,
    range_header: Option<&str>,
) -> http::Response<Vec<u8>> {
    let Some(target) = parse_plugin_uri(uri) else {
        return build_plugin_response(
            http::StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            b"not found".to_vec(),
            &[],
        );
    };

    match target {
        PluginUriTarget::Sdk(file) => match file.as_str() {
            "v1.js" => build_plugin_response(
                http::StatusCode::OK,
                "text/javascript; charset=utf-8",
                SDK_V1_JS.as_bytes().to_vec(),
                &[],
            ),
            "theme.css" => build_plugin_response(
                http::StatusCode::OK,
                "text/css; charset=utf-8",
                SDK_THEME_CSS.as_bytes().to_vec(),
                &[],
            ),
            _ => build_plugin_response(
                http::StatusCode::NOT_FOUND,
                "text/plain; charset=utf-8",
                b"unknown sdk file".to_vec(),
                &[],
            ),
        },
        PluginUriTarget::Audio(token) => serve_audio_token(app, &token, range_header),
        PluginUriTarget::PluginAsset {
            plugin_id,
            rel_path,
        } => serve_plugin_asset_from_dir(&plugins_dir(), &Config::load(), &plugin_id, &rel_path),
    }
}

pub fn serve_plugin_asset_from_dir(
    base_plugins_dir: &Path,
    cfg: &Config,
    plugin_id: &str,
    rel_path: &str,
) -> http::Response<Vec<u8>> {
    if !cfg.enabled_plugins.iter().any(|id| id == plugin_id) {
        return build_plugin_response(
            http::StatusCode::FORBIDDEN,
            "text/plain; charset=utf-8",
            b"plugin is not enabled".to_vec(),
            &[],
        );
    }

    let rel = Path::new(rel_path);
    if rel.is_absolute() {
        return build_plugin_response(
            http::StatusCode::FORBIDDEN,
            "text/plain; charset=utf-8",
            b"invalid path".to_vec(),
            &[],
        );
    }
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                if part.to_string_lossy().starts_with('.') {
                    return build_plugin_response(
                        http::StatusCode::FORBIDDEN,
                        "text/plain; charset=utf-8",
                        b"hidden files are not served".to_vec(),
                        &[],
                    );
                }
            }
            _ => {
                return build_plugin_response(
                    http::StatusCode::FORBIDDEN,
                    "text/plain; charset=utf-8",
                    b"invalid path".to_vec(),
                    &[],
                );
            }
        }
    }

    let plugin_folder = base_plugins_dir.join(plugin_id);
    let Ok(canonical_root) = std::fs::canonicalize(&plugin_folder) else {
        return build_plugin_response(
            http::StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            b"plugin folder missing".to_vec(),
            &[],
        );
    };
    let candidate = plugin_folder.join(rel);
    let Ok(canonical_file) = std::fs::canonicalize(&candidate) else {
        return build_plugin_response(
            http::StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            b"asset not found".to_vec(),
            &[],
        );
    };
    if !canonical_file.starts_with(&canonical_root) || !canonical_file.is_file() {
        return build_plugin_response(
            http::StatusCode::FORBIDDEN,
            "text/plain; charset=utf-8",
            b"asset outside plugin directory".to_vec(),
            &[],
        );
    }

    match std::fs::read(&canonical_file) {
        Ok(bytes) => {
            let mut response = build_plugin_response(
                http::StatusCode::OK,
                content_type_for_path(rel_path),
                bytes,
                &[],
            );
            // An unreadable manifest keeps the strict default policy.
            if let Ok(manifest) = read_manifest_in(&plugin_folder, plugin_id) {
                if let Ok(csp) = http::HeaderValue::from_str(&plugin_csp(&manifest.permissions)) {
                    response.headers_mut().insert("Content-Security-Policy", csp);
                }
            }
            response
        }
        Err(_) => build_plugin_response(
            http::StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            b"could not read asset".to_vec(),
            &[],
        ),
    }
}

fn serve_audio_token<R: Runtime>(
    app: &AppHandle<R>,
    token: &str,
    range_header: Option<&str>,
) -> http::Response<Vec<u8>> {
    let state = app.state::<PluginState>();
    let now = Instant::now();
    let resolved = {
        let mut tokens = state.audio_tokens.lock();
        tokens.retain(|_, entry| entry.expires_at > now);
        tokens
            .get(token)
            .map(|entry| (entry.plugin_id.clone(), entry.audio_path.clone(), entry.mime_type))
    };
    let Some((plugin_id, audio_path, mime_type)) = resolved else {
        return build_plugin_response(
            http::StatusCode::FORBIDDEN,
            "text/plain; charset=utf-8",
            b"expired or invalid audio token".to_vec(),
            &[],
        );
    };

    let cfg = Config::load();
    if !cfg.enabled_plugins.iter().any(|id| id == &plugin_id)
        || !cfg.plugin_audio_grants.iter().any(|id| id == &plugin_id)
    {
        state.revoke_plugin_tokens(&plugin_id);
        return build_plugin_response(
            http::StatusCode::FORBIDDEN,
            "text/plain; charset=utf-8",
            b"audio permission revoked".to_vec(),
            &[],
        );
    }

    let Ok(mut file) = std::fs::File::open(&audio_path) else {
        return build_plugin_response(
            http::StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            b"audio file not found".to_vec(),
            &[],
        );
    };
    let Ok(meta) = file.metadata() else {
        return build_plugin_response(
            http::StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            b"audio metadata unreadable".to_vec(),
            &[],
        );
    };
    let total_len = meta.len();

    if let Some((start, end)) = range_header.and_then(|h| parse_byte_range(h, total_len)) {
        let chunk_len = (end - start + 1) as usize;
        let mut buf = vec![0u8; chunk_len];
        if file.seek(SeekFrom::Start(start)).is_ok() && file.read_exact(&mut buf).is_ok() {
            return build_plugin_response(
                http::StatusCode::PARTIAL_CONTENT,
                mime_type,
                buf,
                &[
                    ("Accept-Ranges", "bytes".to_string()),
                    (
                        "Content-Range",
                        format!("bytes {start}-{end}/{total_len}"),
                    ),
                    ("Content-Length", chunk_len.to_string()),
                ],
            );
        }
    }

    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return build_plugin_response(
            http::StatusCode::INTERNAL_SERVER_ERROR,
            "text/plain; charset=utf-8",
            b"failed to read audio".to_vec(),
            &[],
        );
    }
    build_plugin_response(
        http::StatusCode::OK,
        mime_type,
        buf,
        &[
            ("Accept-Ranges", "bytes".to_string()),
            ("Content-Length", total_len.to_string()),
        ],
    )
}

fn parse_byte_range(header: &str, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let spec = header.trim().strip_prefix("bytes=")?;
    let (start_str, end_str) = spec.split_once('-')?;
    let start: u64 = start_str.trim().parse().ok()?;
    if start >= total_len {
        return None;
    }
    let end: u64 = if end_str.trim().is_empty() {
        total_len - 1
    } else {
        end_str.trim().parse::<u64>().ok()?.min(total_len - 1)
    };
    if end < start {
        return None;
    }
    Some((start, end))
}

// ---------------------------------------------------------------------------
// Discovery, Authorization & Keychain Secrets
// ---------------------------------------------------------------------------

fn read_manifest_in(dir: &Path, dir_name: &str) -> Result<PluginManifest> {
    let manifest_path = dir.join("plugin.toml");
    let raw = std::fs::read_to_string(&manifest_path)
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let manifest: PluginManifest =
        toml::from_str(&raw).with_context(|| "parsing plugin.toml")?;
    validate_manifest(&manifest, dir_name, dir)?;
    Ok(manifest)
}

pub fn list_plugins_in(base_dir: &Path, cfg: &Config) -> Vec<InstalledPluginInfo> {
    let Ok(entries) = std::fs::read_dir(base_dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let is_symlink = ft.is_symlink();
        if !path.is_dir() {
            continue;
        }
        let source = std::fs::read_to_string(path.join(".simstim-source.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<PluginSourceMarker>(&s).ok())
            .map(|m| m.source)
            .unwrap_or_else(|| "local".to_string());
        let readme = std::fs::read_to_string(path.join("README.md")).ok();
        let enabled = cfg.enabled_plugins.iter().any(|id| id == &name);
        let audio_granted = cfg.plugin_audio_grants.iter().any(|id| id == &name);

        match read_manifest_in(&path, &name) {
            Ok(manifest) => items.push(InstalledPluginInfo {
                id: manifest.id.clone(),
                dir_path: path.display().to_string(),
                enabled,
                audio_granted,
                is_symlink,
                source,
                manifest: Some(manifest),
                readme,
                error: None,
            }),
            Err(err) => items.push(InstalledPluginInfo {
                id: name,
                dir_path: path.display().to_string(),
                enabled: false,
                audio_granted,
                is_symlink,
                source,
                manifest: None,
                readme,
                error: Some(format!("{err:#}")),
            }),
        }
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    items
}

fn require_enabled_plugin_in(
    base_dir: &Path,
    cfg: &Config,
    plugin_id: &str,
    required_permission: Option<&str>,
) -> Result<PluginManifest, String> {
    if !is_valid_slug(plugin_id) {
        return Err("invalid plugin id".to_string());
    }
    if !cfg.enabled_plugins.iter().any(|id| id == plugin_id) {
        return Err(format!("plugin '{plugin_id}' is not enabled"));
    }
    let dir = base_dir.join(plugin_id);
    let manifest = read_manifest_in(&dir, plugin_id).map_err(|e| format!("{e:#}"))?;
    if let Some(perm) = required_permission {
        if !manifest.permissions.iter().any(|p| p == perm) {
            return Err(format!(
                "ERR_PERMISSION_DENIED: plugin '{}' does not declare '{perm}'",
                manifest.id
            ));
        }
    }
    Ok(manifest)
}

fn require_enabled_plugin(
    plugin_id: &str,
    required_permission: Option<&str>,
) -> Result<(Config, PluginManifest), String> {
    let cfg = Config::load();
    let manifest = require_enabled_plugin_in(&plugins_dir(), &cfg, plugin_id, required_permission)?;
    Ok((cfg, manifest))
}

#[cfg(target_os = "macos")]
fn keychain_service_for(plugin_id: &str) -> String {
    format!("simstim.plugin.{plugin_id}")
}

#[cfg(target_os = "macos")]
fn plugin_secret_exists(plugin_id: &str, key: &str) -> bool {
    use security_framework::item::{ItemClass, ItemSearchOptions};
    ItemSearchOptions::new()
        .class(ItemClass::generic_password())
        .service(&keychain_service_for(plugin_id))
        .account(key)
        .load_attributes(true)
        .limit(1)
        .search()
        .is_ok_and(|found| !found.is_empty())
}

#[cfg(not(target_os = "macos"))]
fn plugin_secret_exists(_plugin_id: &str, _key: &str) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn read_keychain_secret(plugin_id: &str, key: &str) -> Result<Option<String>, String> {
    match security_framework::passwords::get_generic_password(
        &keychain_service_for(plugin_id),
        key,
    ) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| "invalid UTF-8 secret in Keychain".to_string()),
        Err(e) if e.code() == -25300 => Ok(None),
        Err(_) => Err("could not read macOS Keychain; unlock it and try again".to_string()),
    }
}

#[cfg(not(target_os = "macos"))]
fn read_keychain_secret(_plugin_id: &str, _key: &str) -> Result<Option<String>, String> {
    Err("plugin secrets require macOS Keychain".to_string())
}

#[cfg(target_os = "macos")]
fn write_keychain_secret(plugin_id: &str, key: &str, value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 {
        return Err("secret value must be 1..=8192 bytes".to_string());
    }
    security_framework::passwords::set_generic_password(
        &keychain_service_for(plugin_id),
        key,
        trimmed.as_bytes(),
    )
    .map_err(|_| "could not save secret in macOS Keychain".to_string())
}

#[cfg(not(target_os = "macos"))]
fn write_keychain_secret(_plugin_id: &str, _key: &str, _value: &str) -> Result<(), String> {
    Err("plugin secrets require macOS Keychain".to_string())
}

#[cfg(target_os = "macos")]
fn delete_keychain_secret(plugin_id: &str, key: &str) -> Result<(), String> {
    match security_framework::passwords::delete_generic_password(
        &keychain_service_for(plugin_id),
        key,
    ) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == -25300 => Ok(()),
        Err(_) => Err("could not remove secret from macOS Keychain".to_string()),
    }
}

#[cfg(not(target_os = "macos"))]
fn delete_keychain_secret(_plugin_id: &str, _key: &str) -> Result<(), String> {
    Ok(())
}

fn validate_secret_key(key: &str) -> Result<(), String> {
    if key.is_empty()
        || key.len() > 64
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err("invalid secret key".to_string());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Settings & KV Storage
// ---------------------------------------------------------------------------

/// A damaged file is an error, not an empty map: the next write would
/// otherwise replace everything the plugin had saved.
fn read_json_map(path: &Path) -> Result<BTreeMap<String, Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw)
            .map_err(|e| format!("plugin data file {} is damaged: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("could not read {}: {e}", path.display())),
    }
}

fn write_json_map_atomic(path: &Path, map: &BTreeMap<String, Value>, max_bytes: usize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(map).map_err(|e| e.to_string())?;
    if bytes.len() > max_bytes {
        return Err(format!("plugin data exceeds {} MB limit", max_bytes / (1024 * 1024)));
    }
    write_atomic(path, bytes).map_err(|e| e.to_string())
}

fn resolved_plugin_settings(manifest: &PluginManifest) -> Result<PluginSettingsOut, String> {
    let settings_file = plugin_data_dir(&manifest.id).join("settings.json");
    let stored = read_json_map(&settings_file)?;
    let mut values = BTreeMap::new();
    let mut configured_secrets = BTreeMap::new();

    for spec in &manifest.settings {
        if spec.kind == "secret" {
            configured_secrets.insert(
                spec.key.clone(),
                plugin_secret_exists(&manifest.id, &spec.key),
            );
            continue;
        }
        if let Some(val) = stored.get(&spec.key) {
            values.insert(spec.key.clone(), val.clone());
        } else if let Some(def) = &spec.default {
            values.insert(spec.key.clone(), def.clone());
        }
    }
    Ok(PluginSettingsOut {
        values,
        configured_secrets,
    })
}

// ---------------------------------------------------------------------------
// Lifecycle Hooks Coordination
// ---------------------------------------------------------------------------

pub fn emit_lifecycle_hook<R: Runtime>(app: &AppHandle<R>, hook: &str, path: &str) {
    let cfg = Config::load();
    if cfg.enabled_plugins.is_empty() {
        return;
    }
    let base = plugins_dir();
    let mut targets = Vec::new();
    for id in &cfg.enabled_plugins {
        if let Ok(manifest) = read_manifest_in(&base.join(id), id) {
            if manifest.hooks.iter().any(|h| h == hook) {
                targets.push(manifest.id);
            }
        }
    }
    if targets.is_empty() {
        return;
    }
    let _ = app.emit(
        "plugin-lifecycle-hook",
        PluginHookEventPayload {
            delivery_id: None,
            plugin_ids: targets,
            hook: hook.to_string(),
            path: path.to_string(),
        },
    );
}

/// Runs `on_transcript_ready` across enabled subscribers before automatic
/// summarization (and before `delete_audio_after_retranscribe`). Returns
/// immediately when no enabled plugin subscribes to `on_transcript_ready`.
pub async fn run_transcript_ready_hooks<R: Runtime>(app: &AppHandle<R>, path: &str) {
    let targets = {
        let cfg = Config::load();
        if cfg.enabled_plugins.is_empty() {
            return;
        }
        let base = plugins_dir();
        let mut list = Vec::new();
        for id in &cfg.enabled_plugins {
            if let Ok(manifest) = read_manifest_in(&base.join(id), id) {
                if manifest.hooks.iter().any(|h| h == "on_transcript_ready") {
                    list.push(manifest.id);
                }
            }
        }
        list
    };
    if targets.is_empty() {
        return;
    }

    let Some(delivery_id) = random_hex_token() else {
        return;
    };
    let (tx, mut rx) = oneshot::channel();
    app.state::<PluginState>()
        .pending_hooks
        .lock()
        .insert(delivery_id.clone(), tx);

    let _ = app.emit(
        "plugin-lifecycle-hook",
        PluginHookEventPayload {
            delivery_id: Some(delivery_id.clone()),
            plugin_ids: targets,
            hook: "on_transcript_ready".to_string(),
            path: path.to_string(),
        },
    );

    let started = Instant::now();
    // A finished hook ends the wait at once; the short tick only re-reads
    // whether a long operation currently extends the deadline.
    while tokio::time::timeout(Duration::from_millis(250), &mut rx)
        .await
        .is_err()
    {
        let long_op_active = *app.state::<PluginState>().active_long_ops.lock() > 0;
        let limit = if long_op_active {
            HOOK_LONG_OP_TIMEOUT
        } else {
            HOOK_BASE_TIMEOUT
        };
        if started.elapsed() >= limit {
            tracing::warn!("plugin on_transcript_ready hook timed out for {path}");
            app.state::<PluginState>()
                .pending_hooks
                .lock()
                .remove(&delivery_id);
            break;
        }
    }
}

#[tauri::command]
pub fn plugin_hook_complete(delivery_id: String, state: tauri::State<'_, PluginState>) {
    if let Some(tx) = state.pending_hooks.lock().remove(&delivery_id) {
        let _ = tx.send(());
    }
}

// ---------------------------------------------------------------------------
// Management Commands (Settings > Plugins)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn plugins_dir_path() -> Result<String, String> {
    crate::blocking(move || {
        let dir = plugins_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir.display().to_string())
    })
    .await?
}

#[tauri::command]
pub async fn plugins_list() -> Result<Vec<InstalledPluginInfo>, String> {
    crate::blocking(move || {
        let cfg = Config::load();
        Ok(list_plugins_in(&plugins_dir(), &cfg))
    })
    .await?
}

#[tauri::command]
pub async fn plugins_set_enabled(
    plugin_id: String,
    enabled: bool,
    grant_audio: Option<bool>,
    app: AppHandle,
) -> Result<(), String> {
    let current_ver = app.package_info().version.clone();
    crate::blocking(move || {
        if !is_valid_slug(&plugin_id) {
            return Err("invalid plugin id".to_string());
        }
        if enabled {
            let dir = plugins_dir().join(&plugin_id);
            let manifest = read_manifest_in(&dir, &plugin_id).map_err(|e| format!("{e:#}"))?;
            if !check_host_version_compatible(
                manifest.min_simstim_version.as_deref(),
                &current_ver,
            ) {
                return Err(format!(
                    "plugin '{}' requires Simstim {} or newer",
                    manifest.name,
                    manifest.min_simstim_version.as_deref().unwrap_or("unknown")
                ));
            }
        }

        let mut cfg = Config::load_for_update().map_err(|e| e.to_string())?;
        if enabled {
            if !cfg.enabled_plugins.iter().any(|id| id == &plugin_id) {
                cfg.enabled_plugins.push(plugin_id.clone());
            }
            if let Some(grant) = grant_audio {
                if grant {
                    if !cfg.plugin_audio_grants.iter().any(|id| id == &plugin_id) {
                        cfg.plugin_audio_grants.push(plugin_id.clone());
                    }
                } else {
                    cfg.plugin_audio_grants.retain(|id| id != &plugin_id);
                    app.state::<PluginState>().revoke_plugin_tokens(&plugin_id);
                }
            }
        } else {
            cfg.enabled_plugins.retain(|id| id != &plugin_id);
            app.state::<PluginState>().revoke_plugin_tokens(&plugin_id);
        }
        cfg.save().map_err(|e| e.to_string())?;
        let _ = app.emit("plugins-changed", ());
        Ok(())
    })
    .await?
}

#[tauri::command]
pub async fn plugins_set_audio_grant(
    plugin_id: String,
    granted: bool,
    app: AppHandle,
) -> Result<(), String> {
    crate::blocking(move || {
        if !is_valid_slug(&plugin_id) {
            return Err("invalid plugin id".to_string());
        }
        let mut cfg = Config::load_for_update().map_err(|e| e.to_string())?;
        if granted {
            if !cfg.plugin_audio_grants.iter().any(|id| id == &plugin_id) {
                cfg.plugin_audio_grants.push(plugin_id.clone());
            }
        } else {
            cfg.plugin_audio_grants.retain(|id| id != &plugin_id);
            app.state::<PluginState>().revoke_plugin_tokens(&plugin_id);
        }
        cfg.save().map_err(|e| e.to_string())?;
        let _ = app.emit("plugins-changed", ());
        Ok(())
    })
    .await?
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" || name_str == "node_modules" || name_str == ".DS_Store" {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            return Err(anyhow!("plugin package cannot contain symlinks"));
        }
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        if ft.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else if ft.is_file() {
            std::fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn plugins_install_local(
    source_dir: String,
    symlink: bool,
    app: AppHandle,
) -> Result<InstalledPluginInfo, String> {
    crate::blocking(move || {
        let src = PathBuf::from(&source_dir);
        if !src.is_dir() {
            return Err("selected path is not a folder".to_string());
        }
        let raw_toml = std::fs::read_to_string(src.join("plugin.toml"))
            .map_err(|_| "no plugin.toml found in the selected folder".to_string())?;
        let parsed: PluginManifest =
            toml::from_str(&raw_toml).map_err(|e| format!("invalid plugin.toml: {e}"))?;
        validate_manifest(&parsed, &parsed.id, &src).map_err(|e| format!("{e:#}"))?;

        let base = plugins_dir();
        std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
        let dest = base.join(&parsed.id);

        if std::fs::symlink_metadata(&dest).is_ok() {
            remove_installed_dir(&dest)?;
        }

        if symlink {
            #[cfg(unix)]
            {
                let canonical_src = std::fs::canonicalize(&src).map_err(|e| e.to_string())?;
                std::os::unix::fs::symlink(&canonical_src, &dest).map_err(|e| e.to_string())?;
            }
            #[cfg(not(unix))]
            {
                return Err("symlink dev installs require macOS/Unix".to_string());
            }
        } else {
            let staging = base.join(format!(".staging-{}-{}", parsed.id, std::process::id()));
            let _ = std::fs::remove_dir_all(&staging);
            if let Err(err) = copy_dir_recursive(&src, &staging) {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(format!("could not copy plugin files: {err:#}"));
            }
            let marker = serde_json::to_vec_pretty(&PluginSourceMarker {
                source: "local".to_string(),
                catalog_version: None,
            })
            .unwrap_or_default();
            let _ = std::fs::write(staging.join(".simstim-source.json"), marker);
            std::fs::rename(&staging, &dest).map_err(|e| {
                let _ = std::fs::remove_dir_all(&staging);
                e.to_string()
            })?;
        }

        // The audio approval was given to the code this install replaced.
        let mut cfg = Config::load_for_update().map_err(|e| e.to_string())?;
        if cfg.plugin_audio_grants.iter().any(|id| id == &parsed.id) {
            cfg.plugin_audio_grants.retain(|id| id != &parsed.id);
            cfg.save().map_err(|e| e.to_string())?;
        }
        app.state::<PluginState>().revoke_plugin_tokens(&parsed.id);
        let _ = app.emit("plugins-changed", ());
        list_plugins_in(&base, &cfg)
            .into_iter()
            .find(|p| p.id == parsed.id)
            .ok_or_else(|| "installed plugin could not be listed".to_string())
    })
    .await?
}

fn remove_installed_dir(dest: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(dest).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() {
        std::fs::remove_file(dest).map_err(|e| e.to_string())
    } else {
        trash::delete(dest).map_err(|e| format!("could not move plugin folder to Trash: {e}"))
    }
}

#[tauri::command]
pub async fn plugins_uninstall(
    plugin_id: String,
    delete_data: bool,
    app: AppHandle,
) -> Result<(), String> {
    crate::blocking(move || {
        if !is_valid_slug(&plugin_id) {
            return Err("invalid plugin id".to_string());
        }
        let base = plugins_dir();
        let dest = base.join(&plugin_id);
        let secret_keys: Vec<String> = read_manifest_in(&dest, &plugin_id)
            .ok()
            .map(|m| {
                m.settings
                    .into_iter()
                    .filter(|s| s.kind == "secret")
                    .map(|s| s.key)
                    .collect()
            })
            .unwrap_or_default();

        let mut cfg = Config::load_for_update().map_err(|e| e.to_string())?;
        cfg.enabled_plugins.retain(|id| id != &plugin_id);
        cfg.plugin_audio_grants.retain(|id| id != &plugin_id);
        cfg.save().map_err(|e| e.to_string())?;
        app.state::<PluginState>().revoke_plugin_tokens(&plugin_id);

        if std::fs::symlink_metadata(&dest).is_ok() {
            remove_installed_dir(&dest)?;
        }

        if delete_data {
            let data_dir = plugin_data_dir(&plugin_id);
            if data_dir.exists() {
                let _ = trash::delete(&data_dir);
            }
            for key in secret_keys {
                let _ = delete_keychain_secret(&plugin_id, &key);
            }
        }

        let _ = app.emit("plugins-changed", ());
        Ok(())
    })
    .await?
}

#[tauri::command]
pub async fn plugins_get_settings(plugin_id: String) -> Result<PluginSettingsOut, String> {
    crate::blocking(move || {
        if !is_valid_slug(&plugin_id) {
            return Err("invalid plugin id".to_string());
        }
        let manifest =
            read_manifest_in(&plugins_dir().join(&plugin_id), &plugin_id).map_err(|e| format!("{e:#}"))?;
        resolved_plugin_settings(&manifest)
    })
    .await?
}

#[tauri::command]
pub async fn plugins_save_settings(
    plugin_id: String,
    values: BTreeMap<String, Value>,
    secrets: BTreeMap<String, Option<String>>,
    app: AppHandle,
) -> Result<PluginSettingsOut, String> {
    crate::blocking(move || {
        if !is_valid_slug(&plugin_id) {
            return Err("invalid plugin id".to_string());
        }
        let manifest =
            read_manifest_in(&plugins_dir().join(&plugin_id), &plugin_id).map_err(|e| format!("{e:#}"))?;
        let settings_path = plugin_data_dir(&plugin_id).join("settings.json");
        let mut clean_values = BTreeMap::new();
        for spec in &manifest.settings {
            if spec.kind == "secret" {
                continue;
            }
            if let Some(val) = values.get(&spec.key) {
                // A cleared number field falls back to the default.
                if val.is_null() || (spec.kind == "number" && !val.is_number()) {
                    continue;
                }
                clean_values.insert(spec.key.clone(), val.clone());
            }
        }
        write_json_map_atomic(&settings_path, &clean_values, MAX_STORAGE_BYTES)?;

        for (key, maybe_secret) in secrets {
            validate_secret_key(&key)?;
            if !manifest
                .settings
                .iter()
                .any(|s| s.key == key && s.kind == "secret")
            {
                return Err(format!("unknown secret setting '{key}'"));
            }
            match maybe_secret {
                Some(secret) if !secret.trim().is_empty() => {
                    write_keychain_secret(&plugin_id, &key, &secret)?;
                }
                _ => {
                    delete_keychain_secret(&plugin_id, &key)?;
                }
            }
        }

        let resolved = resolved_plugin_settings(&manifest)?;
        let _ = app.emit(
            "plugin-settings-changed",
            serde_json::json!({
                "pluginId": plugin_id,
                "values": resolved.values,
            }),
        );
        Ok(resolved)
    })
    .await?
}

// ---------------------------------------------------------------------------
// Catalog Browse & Verified SHA-256 Install
// ---------------------------------------------------------------------------

fn build_async_http_client(timeout: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .build()
        .map_err(|e| format!("failed to initialize HTTP client: {e}"))
}

async fn read_bounded_bytes(mut resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("network read failed: {e}"))?
    {
        if out.len() + chunk.len() > max_bytes {
            return Err(format!(
                "response exceeded maximum size of {} MB",
                max_bytes / (1024 * 1024)
            ));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = digest(&SHA256, bytes);
    let mut hex = String::with_capacity(64);
    for b in digest.as_ref() {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

#[tauri::command]
pub async fn plugins_browse_catalog(app: AppHandle) -> Result<Vec<CatalogPluginEntry>, String> {
    let client = build_async_http_client(Duration::from_secs(20))?;
    let resp = client
        .get(CATALOG_INDEX_URL)
        .send()
        .await
        .map_err(|e| format!("Could not reach GitHub plugin catalog: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "GitHub plugin catalog returned HTTP {}",
            resp.status().as_u16()
        ));
    }
    let bytes = read_bounded_bytes(resp, 2 * 1024 * 1024).await?;
    let index: CatalogIndex = serde_json::from_slice(&bytes)
        .map_err(|_| "Invalid plugin catalog format".to_string())?;
    if index.schema_version != 1 {
        return Err("This version of Simstim needs an update to read the plugin catalog.".to_string());
    }

    let current_ver = app.package_info().version.clone();
    let installed: HashMap<String, String> = crate::blocking(move || {
        let cfg = Config::load();
        list_plugins_in(&plugins_dir(), &cfg)
            .into_iter()
            .filter_map(|p| p.manifest.map(|m| (p.id, m.version)))
            .collect()
    })
    .await?;

    let mut entries = index.plugins;
    for item in &mut entries {
        item.installed_version = installed.get(&item.id).cloned();
        item.compatible =
            check_host_version_compatible(item.min_simstim_version.as_deref(), &current_ver);
    }
    Ok(entries)
}

pub fn verify_and_stage_catalog_files(
    base_plugins_dir: &Path,
    entry: &CatalogPluginEntry,
    downloaded: &HashMap<String, Vec<u8>>,
) -> Result<PathBuf, String> {
    if !is_valid_slug(&entry.id) || RESERVED_PLUGIN_IDS.contains(&entry.id.as_str()) {
        return Err("invalid plugin id in catalog".to_string());
    }
    if entry.files.is_empty() || entry.files.len() > 64 {
        return Err("invalid file count in catalog entry".to_string());
    }

    std::fs::create_dir_all(base_plugins_dir).map_err(|e| e.to_string())?;
    let staging = base_plugins_dir.join(format!(
        ".catalog-staging-{}-{}",
        entry.id,
        random_hex_token().unwrap_or_else(|| "tmp".to_string())
    ));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;

    let result = (|| -> Result<(), String> {
        for file_spec in &entry.files {
            validate_safe_rel_path(&file_spec.path, false)?;
            let Some(bytes) = downloaded.get(&file_spec.path) else {
                return Err(format!("missing downloaded file '{}'", file_spec.path));
            };
            if bytes.len() as u64 != file_spec.bytes {
                return Err(format!(
                    "size mismatch for '{}' (expected {} bytes, got {})",
                    file_spec.path,
                    file_spec.bytes,
                    bytes.len()
                ));
            }
            let actual_hash = sha256_hex(bytes);
            if !actual_hash.eq_ignore_ascii_case(&file_spec.sha256) {
                return Err(format!("SHA-256 verification failed for '{}'", file_spec.path));
            }
            let out_path = staging.join(&file_spec.path);
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&out_path, bytes).map_err(|e| e.to_string())?;
        }

        let manifest =
            read_manifest_in(&staging, &entry.id).map_err(|e| format!("invalid manifest: {e:#}"))?;
        if manifest.version != entry.version {
            return Err("manifest version does not match catalog entry".to_string());
        }
        // The user approved the permissions Browse displayed, nothing more.
        if manifest.permissions != entry.permissions {
            return Err("manifest permissions do not match catalog entry".to_string());
        }

        let marker = serde_json::to_vec_pretty(&PluginSourceMarker {
            source: "catalog".to_string(),
            catalog_version: Some(entry.version.clone()),
        })
        .map_err(|e| e.to_string())?;
        std::fs::write(staging.join(".simstim-source.json"), marker).map_err(|e| e.to_string())?;
        Ok(())
    })();

    if let Err(err) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err);
    }

    let dest = base_plugins_dir.join(&entry.id);
    if std::fs::symlink_metadata(&dest).is_ok() {
        if let Err(err) = remove_installed_dir(&dest) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(err);
        }
    }
    std::fs::rename(&staging, &dest).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        e.to_string()
    })?;
    Ok(dest)
}

#[tauri::command]
pub async fn plugins_install_catalog(
    entry: CatalogPluginEntry,
    grant_audio: bool,
    app: AppHandle,
) -> Result<InstalledPluginInfo, String> {
    let current_ver = app.package_info().version.clone();
    if !check_host_version_compatible(entry.min_simstim_version.as_deref(), &current_ver) {
        return Err(format!(
            "plugin '{}' requires Simstim {} or newer",
            entry.name,
            entry.min_simstim_version.as_deref().unwrap_or("unknown")
        ));
    }

    let git_ref = entry.commit.as_deref().unwrap_or("main");
    if git_ref.contains(['/', '.', '?', '#']) && git_ref != "main" {
        return Err("invalid catalog commit ref".to_string());
    }
    let client = build_async_http_client(Duration::from_secs(30))?;
    let mut downloaded = HashMap::new();
    for file_spec in &entry.files {
        validate_safe_rel_path(&file_spec.path, false)?;
        if file_spec.bytes > 2 * 1024 * 1024 {
            return Err(format!("catalog file '{}' exceeds 2 MB limit", file_spec.path));
        }
        let url = format!(
            "{CATALOG_RAW_BASE}/{git_ref}/plugins/{}/{}",
            entry.id, file_spec.path
        );
        let resp = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("failed downloading '{}': {e}", file_spec.path))?;
        if !resp.status().is_success() {
            return Err(format!(
                "failed downloading '{}': HTTP {}",
                file_spec.path,
                resp.status().as_u16()
            ));
        }
        let bytes = read_bounded_bytes(resp, 2 * 1024 * 1024).await?;
        downloaded.insert(file_spec.path.clone(), bytes);
    }

    crate::blocking(move || {
        let base = plugins_dir();
        verify_and_stage_catalog_files(&base, &entry, &downloaded)?;

        let mut cfg = Config::load_for_update().map_err(|e| e.to_string())?;
        if !cfg.enabled_plugins.iter().any(|id| id == &entry.id) {
            cfg.enabled_plugins.push(entry.id.clone());
        }
        let needs_audio = entry.permissions.iter().any(|p| p == "audio:read");
        if needs_audio && grant_audio {
            if !cfg.plugin_audio_grants.iter().any(|id| id == &entry.id) {
                cfg.plugin_audio_grants.push(entry.id.clone());
            }
        } else {
            cfg.plugin_audio_grants.retain(|id| id != &entry.id);
        }
        cfg.save().map_err(|e| e.to_string())?;

        let _ = app.emit("plugins-changed", ());
        list_plugins_in(&base, &cfg)
            .into_iter()
            .find(|p| p.id == entry.id)
            .ok_or_else(|| "installed plugin missing from list".to_string())
    })
    .await?
}

// ---------------------------------------------------------------------------
// Plugin SDK RPC Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn plugin_get_runtime_settings(plugin_id: String) -> Result<BTreeMap<String, Value>, String> {
    crate::blocking(move || {
        let (_, manifest) = require_enabled_plugin(&plugin_id, None)?;
        Ok(resolved_plugin_settings(&manifest)?.values)
    })
    .await?
}

#[tauri::command]
pub async fn plugin_storage_get(
    plugin_id: String,
    key: String,
) -> Result<Option<Value>, String> {
    crate::blocking(move || {
        let _ = require_enabled_plugin(&plugin_id, None)?;
        let map = read_json_map(&plugin_data_dir(&plugin_id).join("storage.json"))?;
        Ok(map.get(&key).cloned())
    })
    .await?
}

#[tauri::command]
pub async fn plugin_storage_set(
    plugin_id: String,
    key: String,
    value: Value,
    app: AppHandle,
) -> Result<(), String> {
    crate::blocking(move || {
        if key.is_empty() || key.len() > 256 {
            return Err("storage key must be 1..=256 bytes".to_string());
        }
        let _ = require_enabled_plugin(&plugin_id, None)?;
        let state = app.state::<PluginState>();
        let _guard = state.storage_gate.lock();
        let path = plugin_data_dir(&plugin_id).join("storage.json");
        let mut map = read_json_map(&path)?;
        map.insert(key, value);
        write_json_map_atomic(&path, &map, MAX_STORAGE_BYTES)
    })
    .await?
}

#[tauri::command]
pub async fn plugin_storage_delete(
    plugin_id: String,
    key: String,
    app: AppHandle,
) -> Result<(), String> {
    crate::blocking(move || {
        let _ = require_enabled_plugin(&plugin_id, None)?;
        let state = app.state::<PluginState>();
        let _guard = state.storage_gate.lock();
        let path = plugin_data_dir(&plugin_id).join("storage.json");
        let mut map = read_json_map(&path)?;
        map.remove(&key);
        write_json_map_atomic(&path, &map, MAX_STORAGE_BYTES)
    })
    .await?
}

#[tauri::command]
pub async fn plugin_storage_list_keys(plugin_id: String) -> Result<Vec<String>, String> {
    crate::blocking(move || {
        let _ = require_enabled_plugin(&plugin_id, None)?;
        let map = read_json_map(&plugin_data_dir(&plugin_id).join("storage.json"))?;
        Ok(map.into_keys().collect())
    })
    .await?
}

#[tauri::command]
pub async fn plugin_secret_get(plugin_id: String, key: String) -> Result<Option<String>, String> {
    crate::blocking(move || {
        validate_secret_key(&key)?;
        let _ = require_enabled_plugin(&plugin_id, Some("secrets"))?;
        read_keychain_secret(&plugin_id, &key)
    })
    .await?
}

#[tauri::command]
pub async fn plugin_secret_set(
    plugin_id: String,
    key: String,
    value: String,
) -> Result<(), String> {
    crate::blocking(move || {
        validate_secret_key(&key)?;
        let _ = require_enabled_plugin(&plugin_id, Some("secrets"))?;
        write_keychain_secret(&plugin_id, &key, &value)
    })
    .await?
}

#[tauri::command]
pub async fn plugin_secret_delete(plugin_id: String, key: String) -> Result<(), String> {
    crate::blocking(move || {
        validate_secret_key(&key)?;
        let _ = require_enabled_plugin(&plugin_id, Some("secrets"))?;
        delete_keychain_secret(&plugin_id, &key)
    })
    .await?
}

// ---------------------------------------------------------------------------
// Calls Read / Write / Audio
// ---------------------------------------------------------------------------

fn paths_match(candidate: Option<&Path>, canonical_target: &Path) -> bool {
    let Some(p) = candidate else {
        return false;
    };
    if p == canonical_target {
        return true;
    }
    std::fs::canonicalize(p)
        .map(|canon| canon == canonical_target)
        .unwrap_or(false)
}

fn read_plugin_call_at(
    output_dir: &Path,
    path: &Path,
    active_path: Option<&Path>,
    finalizing_path: Option<&Path>,
) -> Result<PluginCallData, String> {
    let resolved = crate::sessions::note_in_dir(output_dir, path).map_err(|e| e.to_string())?;
    if crate::loops::is_open_loops_file(&resolved) {
        return Err("Open loops.md is not a call session; use simstim.loops".to_string());
    }
    let data = parse_session(&resolved).map_err(|e| e.to_string())?;
    let meta = parse_meta(&resolved).map_err(|e| e.to_string())?;
    let is_recording = paths_match(active_path, &resolved);
    let has_audio = if is_recording || paths_match(finalizing_path, &resolved) {
        false
    } else {
        crate::retranscribe::resolve_audio_path(&resolved).is_some()
    };
    Ok(PluginCallData {
        path: resolved.display().to_string(),
        title: data.title,
        date: data.date,
        duration_secs: meta.duration_secs,
        people: data.people,
        frontmatter: data.extra_frontmatter.into_iter().collect(),
        notes: data.notes,
        summary: data.summary,
        summary_model: data.summary_model,
        transcript: data.transcript,
        has_audio,
        is_recording,
    })
}

#[tauri::command]
pub async fn plugin_calls_list(plugin_id: String) -> Result<Vec<crate::sessions::SessionMeta>, String> {
    crate::blocking(move || {
        let (cfg, _) = require_enabled_plugin(&plugin_id, Some("calls:read"))?;
        Ok(crate::sessions::list_sessions_in(&cfg.output_dir))
    })
    .await?
}

#[tauri::command]
pub async fn plugin_calls_search(
    plugin_id: String,
    query: String,
) -> Result<Vec<crate::sessions::SearchHit>, String> {
    crate::blocking(move || {
        let (cfg, _) = require_enabled_plugin(&plugin_id, Some("calls:read"))?;
        Ok(crate::sessions::search_sessions_in(&cfg.output_dir, &query))
    })
    .await?
}

#[tauri::command]
pub async fn plugin_calls_read(
    plugin_id: String,
    path: String,
    app: AppHandle,
) -> Result<PluginCallData, String> {
    crate::blocking(move || {
        let (cfg, _) = require_enabled_plugin(&plugin_id, Some("calls:read"))?;
        let state = app.state::<AppState>();
        let md = PathBuf::from(&path);
        let active = state.active_output_path();
        let finalizing = state.finalizing_match(&md);
        read_plugin_call_at(&cfg.output_dir, &md, active.as_deref(), finalizing.as_deref())
    })
    .await?
}

#[tauri::command]
pub async fn plugin_calls_create(
    plugin_id: String,
    input: PluginCallCreateInput,
    app: AppHandle,
) -> Result<serde_json::Value, String> {
    crate::blocking(move || {
        let (cfg, _) = require_enabled_plugin(&plugin_id, Some("calls:write"))?;
        std::fs::create_dir_all(&cfg.output_dir).map_err(|e| e.to_string())?;
        let now = Local::now();
        let mut out_path = simstim_transcript::output_path(&cfg.output_dir, now);
        let mut suffix = 2u32;
        while out_path.exists() {
            out_path = cfg.output_dir.join(format!(
                "{} call {suffix}.md",
                now.format("%Y-%m-%d %H-%M-%S")
            ));
            suffix += 1;
        }

        crate::session_files::edit(&out_path, || {
            let mut transcript = Transcript::new(now);
            if let Some(raw_date) = &input.date {
                DateTime::parse_from_rfc3339(raw_date)
                    .with_context(|| "date must be valid RFC3339")?;
                transcript.set_raw_date(raw_date.clone());
            }
            if let Some(title) = input.title {
                let clean = title.trim();
                if !clean.is_empty() {
                    transcript.set_title(clean.to_string());
                    transcript.set_title_by(Some(format!("plugin:{plugin_id}")));
                }
            }
            if let Some(people) = input.people {
                transcript.set_people(people);
            }
            if let Some(fm) = input.frontmatter {
                for (k, v) in fm {
                    transcript.patch_extra_frontmatter(&k, Some(&v))?;
                }
            }
            if let Some(notes) = input.notes {
                transcript.set_notes(demote_section_headings(&notes));
            }
            if let Some(summary) = input.summary {
                transcript.set_summary(summary, Some(format!("plugin:{plugin_id}")));
            }
            if let Some(raw_tx) = input.transcript {
                transcript.set_raw_transcript(demote_section_headings(&raw_tx.replace("\r\n", "\n")));
            }
            transcript.save(&out_path)
        })
        .map_err(|e| e.to_string())?;

        let path_str = out_path.display().to_string();
        let _ = app.emit(
            "session-updated",
            SessionUpdatedPayload {
                path: path_str.clone(),
                fields: vec!["created".to_string()],
                source_plugin_id: Some(plugin_id),
            },
        );
        Ok(serde_json::json!({ "path": path_str }))
    })
    .await?
}

/// Who else may currently write the call a plugin wants to patch.
#[derive(Default)]
pub struct CallWriters<'a> {
    pub active_path: Option<&'a Path>,
    pub active_pending: Option<Arc<Mutex<crate::session::PendingEdits>>>,
    pub finalizing_path: Option<&'a Path>,
    /// An accurate pass will still replace this call's transcript.
    pub retranscribing: bool,
}

pub fn apply_plugin_call_patch_in(
    output_dir: &Path,
    path: &Path,
    plugin_id: &str,
    patch: PluginCallPatch,
    writers: CallWriters<'_>,
) -> Result<(PathBuf, Vec<String>), String> {
    let resolved = crate::sessions::note_in_dir(output_dir, path).map_err(|e| e.to_string())?;
    if crate::loops::is_open_loops_file(&resolved) {
        return Err("Open loops.md is not a call session; use simstim.loops".to_string());
    }

    if paths_match(writers.finalizing_path, &resolved) {
        return Err("ERR_FINALIZING: call is currently saving; retry in a moment".to_string());
    }

    if paths_match(writers.active_path, &resolved) {
        if patch.transcript.is_some()
            || patch.summary.is_some()
            || patch.people.is_some()
            || patch.expected_notes.is_some()
            || patch.expected_summary.is_some()
            || patch.expected_transcript.is_some()
        {
            return Err(
                "ERR_RECORDING_ACTIVE: cannot edit transcript or summary while recording; use on_transcript_ready"
                    .to_string(),
            );
        }
        let Some(pending) = writers.active_pending else {
            return Err("ERR_RECORDING_ACTIVE: active session worker unavailable".to_string());
        };
        let mut fm_updates = Vec::new();
        if let Some(fm) = &patch.frontmatter {
            for (k, v) in fm {
                match v {
                    Some(val) if !val.trim().is_empty() => {
                        simstim_transcript::sanitize_frontmatter_entry(k, val)
                            .map_err(|e| e.to_string())?;
                    }
                    _ if simstim_transcript::is_reserved_frontmatter_key(k.trim()) => {
                        return Err(format!("frontmatter key '{}' is reserved", k.trim()));
                    }
                    _ => {}
                }
                fm_updates.push((k.clone(), v.clone()));
            }
        }
        let mut changed = Vec::new();
        let mut guard = pending.lock();
        if patch.title.is_some() {
            changed.push("title".to_string());
        }
        if patch.notes.is_some() {
            changed.push("notes".to_string());
        }
        guard.update(
            patch.title.map(|t| {
                let clean = t.trim();
                if clean.is_empty() {
                    "Untitled".to_string()
                } else {
                    clean.to_string()
                }
            }),
            patch.notes.map(|n| demote_section_headings(&n)),
        );
        if !fm_updates.is_empty() {
            changed.push("frontmatter".to_string());
            guard.update_frontmatter(fm_updates);
        }
        return Ok((resolved, changed));
    }

    if writers.retranscribing && patch.transcript.is_some() {
        return Err(
            "ERR_RETRANSCRIBING: accurate transcript pass is running on this call".to_string(),
        );
    }

    let mut changed = Vec::new();
    crate::session_files::edit(&resolved, || {
        let existing = parse_session(&resolved)?;
        let meta = parse_meta(&resolved)?;

        if let Some(exp) = &patch.expected_notes {
            if existing.notes != exp.trim() && &existing.notes != exp {
                return Err(anyhow!("ERR_CONFLICT: notes changed on disk"));
            }
        }
        if let Some(exp) = &patch.expected_summary {
            if existing.summary != exp.trim() && &existing.summary != exp {
                return Err(anyhow!("ERR_CONFLICT: summary changed on disk"));
            }
        }
        if let Some(exp) = &patch.expected_transcript {
            if existing.transcript != exp.trim() && &existing.transcript != exp {
                return Err(anyhow!("ERR_CONFLICT: transcript changed on disk"));
            }
        }

        let started_at = DateTime::parse_from_rfc3339(&existing.date)
            .map(|dt| dt.with_timezone(&Local))
            .unwrap_or_else(|_| Local::now());
        let mut transcript = Transcript::new(started_at);
        transcript.set_raw_date(existing.date.clone());
        transcript.set_asr(meta.asr.clone());
        if let Some(duration_secs) = meta.duration_secs {
            transcript.set_duration_secs(duration_secs);
        }
        if let Some(audio_from_secs) = meta.audio_from_secs {
            transcript.set_audio_from_secs(audio_from_secs);
        }

        if let Some(new_title) = patch.title {
            let clean = new_title.trim();
            let final_title = if clean.is_empty() { "Untitled" } else { clean };
            transcript.set_title(final_title.to_string());
            transcript.set_title_by(Some(format!("plugin:{plugin_id}")));
            changed.push("title".to_string());
        } else {
            transcript.set_title(existing.title);
            transcript.set_title_by(existing.title_by);
        }

        if let Some(new_people) = patch.people {
            transcript.set_people(new_people);
            changed.push("people".to_string());
        } else {
            transcript.set_people(existing.people);
        }

        transcript.set_extra_frontmatter(existing.extra_frontmatter);
        if let Some(fm) = patch.frontmatter {
            for (k, v) in fm {
                transcript.patch_extra_frontmatter(&k, v.as_deref())?;
            }
            changed.push("frontmatter".to_string());
        }

        if let Some(new_notes) = patch.notes {
            transcript.set_notes(demote_section_headings(&new_notes));
            changed.push("notes".to_string());
        } else {
            transcript.set_notes(existing.notes);
        }

        if let Some(new_summary) = patch.summary {
            let label = patch
                .summary_model
                .unwrap_or_else(|| format!("plugin:{plugin_id}"));
            transcript.set_summary(new_summary, Some(label));
            changed.push("summary".to_string());
        } else {
            transcript.set_summary(existing.summary, existing.summary_model);
            transcript.set_summary_style(existing.summary_style);
            transcript.set_summary_prompt(existing.summary_prompt);
        }

        if let Some(new_tx) = patch.transcript {
            let normalized = new_tx.replace("\r\n", "\n");
            transcript.set_raw_transcript(demote_section_headings(normalized.trim()));
            changed.push("transcript".to_string());
        } else {
            transcript.set_raw_transcript(existing.transcript);
        }

        transcript.save(&resolved)
    })
    .map_err(|e| format!("{e:#}"))?;

    crate::sessions::invalidate_meta_cache(&resolved);
    Ok((resolved, changed))
}

#[tauri::command]
pub async fn plugin_calls_update(
    plugin_id: String,
    path: String,
    patch: PluginCallPatch,
    app: AppHandle,
) -> Result<Option<PluginCallData>, String> {
    crate::blocking(move || {
        let (cfg, manifest) = require_enabled_plugin(&plugin_id, Some("calls:write"))?;
        let state = app.state::<AppState>();
        let md = PathBuf::from(&path);
        let active = state.active_output_path();
        let active_pending = state.active_pending_edits();
        let finalizing = state.finalizing_match(&md);
        let retranscribing = app
            .state::<crate::retranscribe::RetranscribeState>()
            .will_rewrite(&std::fs::canonicalize(&md).unwrap_or_else(|_| md.clone()));

        let (resolved, fields) = apply_plugin_call_patch_in(
            &cfg.output_dir,
            &md,
            &plugin_id,
            patch,
            CallWriters {
                active_path: active.as_deref(),
                active_pending,
                finalizing_path: finalizing.as_deref(),
                retranscribing,
            },
        )?;

        let resolved_str = resolved.display().to_string();
        if !fields.is_empty() {
            let _ = app.emit(
                "session-updated",
                SessionUpdatedPayload {
                    path: resolved_str,
                    fields,
                    source_plugin_id: Some(plugin_id),
                },
            );
        }

        // Write access alone must not double as a way to read calls.
        if !manifest.permissions.iter().any(|p| p == "calls:read") {
            return Ok(None);
        }
        read_plugin_call_at(&cfg.output_dir, &resolved, active.as_deref(), finalizing.as_deref())
            .map(Some)
    })
    .await?
}

fn random_hex_token() -> Option<String> {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 16];
    rng.fill(&mut bytes).ok()?;
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Some(out)
}

fn resolve_authorized_call_audio(
    cfg: &Config,
    plugin_id: &str,
    call_path: &Path,
    active_path: Option<&Path>,
    finalizing_path: Option<&Path>,
) -> Result<(PathBuf, PathBuf, &'static str, &'static str), String> {
    let _ = require_enabled_plugin_in(&plugins_dir(), cfg, plugin_id, Some("audio:read"))?;
    if !cfg.plugin_audio_grants.iter().any(|id| id == plugin_id) {
        return Err(
            "ERR_AUDIO_NOT_GRANTED: reading call audio requires explicit user approval in Settings > Plugins"
                .to_string(),
        );
    }
    let resolved_md =
        crate::sessions::note_in_dir(&cfg.output_dir, call_path).map_err(|e| e.to_string())?;
    if paths_match(active_path, &resolved_md) || paths_match(finalizing_path, &resolved_md)
    {
        return Err("ERR_RECORDING_ACTIVE: audio is not finalized while recording or saving".to_string());
    }
    let Some(audio_path) = crate::retranscribe::resolve_audio_path(&resolved_md) else {
        return Err("ERR_NO_AUDIO: this call has no retained audio file".to_string());
    };
    let ext = audio_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let (format, mime) = match ext.as_str() {
        "m4a" | "aac" => ("aac", "audio/mp4"),
        "flac" => ("flac", "audio/flac"),
        _ => ("wav", "audio/wav"),
    };
    Ok((resolved_md, audio_path, format, mime))
}

#[tauri::command]
pub async fn plugin_calls_get_audio(
    plugin_id: String,
    path: String,
    app: AppHandle,
) -> Result<Option<PluginAudioInfo>, String> {
    crate::blocking(move || {
        let cfg = Config::load();
        let state = app.state::<AppState>();
        let md = PathBuf::from(&path);
        let active = state.active_output_path();
        let finalizing = state.finalizing_match(&md);
        let (_, audio_path, format, mime_type) = match resolve_authorized_call_audio(
            &cfg,
            &plugin_id,
            &md,
            active.as_deref(),
            finalizing.as_deref(),
        ) {
            Ok(found) => found,
            Err(err) if err.starts_with("ERR_NO_AUDIO:") => return Ok(None),
            Err(err) => return Err(err),
        };
        let bytes = std::fs::metadata(&audio_path)
            .map(|m| m.len())
            .map_err(|e| e.to_string())?;
        let token = random_hex_token().ok_or_else(|| "could not mint audio token".to_string())?;
        let now = Instant::now();
        {
            let plugin_state = app.state::<PluginState>();
            let mut tokens = plugin_state.audio_tokens.lock();
            tokens.retain(|_, entry| entry.expires_at > now);
            tokens.insert(
                token.clone(),
                AudioCapabilityToken {
                    plugin_id,
                    audio_path,
                    mime_type,
                    expires_at: now + AUDIO_TOKEN_TTL,
                },
            );
        }
        Ok(Some(PluginAudioInfo {
            format: format.to_string(),
            mime_type: mime_type.to_string(),
            bytes,
            sample_rate_hz: 16_000,
            channels: 2,
            channel_layout: ["me", "them"],
            url: format!("simstim-plugin://localhost/audio/{token}"),
        }))
    })
    .await?
}

// ---------------------------------------------------------------------------
// Workspace Files (Notes Folder)
// ---------------------------------------------------------------------------

fn validate_safe_rel_path(rel_path: &str, allow_empty: bool) -> Result<PathBuf, String> {
    let trimmed = rel_path.trim().trim_start_matches("./");
    if trimmed.is_empty() {
        if allow_empty {
            return Ok(PathBuf::new());
        }
        return Err("path cannot be empty".to_string());
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err("path must be relative to the notes folder".to_string());
    }
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if s.starts_with('.') {
                    return Err("hidden dotfiles are not accessible to plugins".to_string());
                }
                clean.push(part);
            }
            _ => return Err("path traversal ('..') is not allowed".to_string()),
        }
    }
    Ok(clean)
}

fn ensure_no_symlink_escape(root: &Path, rel: &Path) -> Result<PathBuf, String> {
    let canonical_root = std::fs::canonicalize(root).map_err(|e| e.to_string())?;
    let mut cur = canonical_root.clone();
    for part in rel.components() {
        let Component::Normal(seg) = part else {
            return Err("invalid path component".to_string());
        };
        cur.push(seg);
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err("symlinks in the notes folder are not accessible to plugins".to_string());
            }
        }
    }
    if !cur.starts_with(&canonical_root) {
        return Err("path escapes notes folder".to_string());
    }
    Ok(cur)
}

fn is_audio_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| AUDIO_EXTS.iter().any(|a| ext.eq_ignore_ascii_case(a)))
}

fn content_looks_like_call_session(content: &str) -> bool {
    let Some(rest) = content.strip_prefix("---\n") else {
        return false;
    };
    let Some(end) = rest.find("\n---\n") else {
        return false;
    };
    let fm = &rest[..end];
    let body = &rest[end + 5..];
    let has_date = fm.lines().any(|l| l.starts_with("date: "));
    let has_tx = body.lines().any(|l| l == "## Transcript");
    has_date && has_tx
}

pub fn workspace_write_in(
    output_dir: &Path,
    rel_path: &str,
    content: &str,
    expected_content: Option<&str>,
) -> Result<(), String> {
    if content.len() > MAX_WORKSPACE_FILE_BYTES {
        return Err("file exceeds 10 MB limit".to_string());
    }
    let rel = validate_safe_rel_path(rel_path, false)?;
    let target = ensure_no_symlink_escape(output_dir, &rel)?;
    if crate::loops::is_open_loops_file(&target) {
        return Err("use simstim.loops to read or update Open loops.md".to_string());
    }
    if is_audio_extension(&target) {
        return Err("plugins cannot write audio files".to_string());
    }
    let ext = target
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !ALLOWED_WORKSPACE_WRITE_EXTS.contains(&ext.as_str()) {
        return Err(format!("unsupported workspace file extension '.{ext}'"));
    }

    let is_root_file = rel.components().count() == 1;
    if target.is_file() && parse_session(&target).is_ok() {
        return Err(
            "target is a call session file; use simstim.calls.update instead of workspace.writeFile"
                .to_string(),
        );
    }
    if is_root_file && ext == "md" && content_looks_like_call_session(content) {
        return Err(
            "top-level Markdown files with call frontmatter and '## Transcript' must be created via simstim.calls.create"
                .to_string(),
        );
    }

    if let Some(expected) = expected_content {
        let current = std::fs::read_to_string(&target).unwrap_or_default();
        if current != expected {
            return Err("ERR_CONFLICT: workspace file changed on disk".to_string());
        }
    }

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    write_atomic(&target, content.as_bytes()).map_err(|e| e.to_string())
}

/// Notes-folder files this plugin created, and so may move to the Trash.
fn created_files_path(plugin_id: &str) -> PathBuf {
    plugin_data_dir(plugin_id).join("created-files.json")
}

pub fn workspace_delete_in(output_dir: &Path, rel_path: &str) -> Result<(), String> {
    let rel = validate_safe_rel_path(rel_path, false)?;
    let target = ensure_no_symlink_escape(output_dir, &rel)?;
    if !target.is_file() {
        return Err("file does not exist".to_string());
    }
    if crate::loops::is_open_loops_file(&target) {
        return Err("plugins cannot delete Open loops.md".to_string());
    }
    if is_audio_extension(&target) {
        return Err("plugins cannot delete audio files".to_string());
    }
    if parse_session(&target).is_ok() {
        return Err("plugins cannot delete call sessions".to_string());
    }
    trash::delete(&target).map_err(|e| format!("could not move file to Trash: {e}"))
}

#[tauri::command]
pub async fn plugin_workspace_list(
    plugin_id: String,
    subdir: Option<String>,
) -> Result<Vec<PluginWorkspaceFileEntry>, String> {
    crate::blocking(move || {
        let (cfg, _) = require_enabled_plugin(&plugin_id, Some("workspace:read"))?;
        let rel = validate_safe_rel_path(subdir.as_deref().unwrap_or(""), true)?;
        let dir = ensure_no_symlink_escape(&cfg.output_dir, &rel)?;
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let canonical_root = std::fs::canonicalize(&cfg.output_dir).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        collect_workspace_files(&canonical_root, &dir, 0, &mut out);
        out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        Ok(out)
    })
    .await?
}

fn collect_workspace_files(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<PluginWorkspaceFileEntry>,
) {
    if depth > 4 || out.len() >= 2000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            collect_workspace_files(root, &path, depth + 1, out);
        } else if ft.is_file() && !is_audio_extension(&path) {
            if let (Ok(rel), Ok(meta)) = (path.strip_prefix(root), entry.metadata()) {
                let modified_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                out.push(PluginWorkspaceFileEntry {
                    rel_path: rel.to_string_lossy().replace('\\', "/"),
                    bytes: meta.len(),
                    modified_ms,
                });
            }
        }
    }
}

#[tauri::command]
pub async fn plugin_workspace_read(
    plugin_id: String,
    rel_path: String,
) -> Result<String, String> {
    crate::blocking(move || {
        let (cfg, _) = require_enabled_plugin(&plugin_id, Some("workspace:read"))?;
        let rel = validate_safe_rel_path(&rel_path, false)?;
        let target = ensure_no_symlink_escape(&cfg.output_dir, &rel)?;
        if is_audio_extension(&target) {
            return Err("audio files are not readable via workspace.readFile; use calls.getAudio".to_string());
        }
        let meta = std::fs::metadata(&target).map_err(|_| "file not found".to_string())?;
        if meta.len() as usize > MAX_WORKSPACE_FILE_BYTES {
            return Err("file exceeds 10 MB limit".to_string());
        }
        std::fs::read_to_string(&target).map_err(|e| e.to_string())
    })
    .await?
}

#[tauri::command]
pub async fn plugin_workspace_write(
    plugin_id: String,
    rel_path: String,
    content: String,
    expected_content: Option<String>,
    app: AppHandle,
) -> Result<(), String> {
    crate::blocking(move || {
        let (cfg, _) = require_enabled_plugin(&plugin_id, Some("workspace:write"))?;
        let rel = validate_safe_rel_path(&rel_path, false)?;
        let target = ensure_no_symlink_escape(&cfg.output_dir, &rel)?;
        let gate = app.state::<PluginState>().workspace_gate(&target);
        let _lock = gate.lock();
        let is_new = !target.exists();
        workspace_write_in(
            &cfg.output_dir,
            &rel_path,
            &content,
            expected_content.as_deref(),
        )?;
        if is_new {
            let state = app.state::<PluginState>();
            let _guard = state.storage_gate.lock();
            let mut created = read_json_map(&created_files_path(&plugin_id))?;
            created.insert(rel.to_string_lossy().into_owned(), Value::Bool(true));
            write_json_map_atomic(&created_files_path(&plugin_id), &created, MAX_STORAGE_BYTES)?;
        }
        Ok(())
    })
    .await?
}

#[tauri::command]
pub async fn plugin_workspace_delete(
    plugin_id: String,
    rel_path: String,
    app: AppHandle,
) -> Result<(), String> {
    crate::blocking(move || {
        let (cfg, _) = require_enabled_plugin(&plugin_id, Some("workspace:write"))?;
        let rel = validate_safe_rel_path(&rel_path, false)?;
        let target = ensure_no_symlink_escape(&cfg.output_dir, &rel)?;
        let gate = app.state::<PluginState>().workspace_gate(&target);
        let _lock = gate.lock();
        let state = app.state::<PluginState>();
        let _guard = state.storage_gate.lock();
        let mut created = read_json_map(&created_files_path(&plugin_id))?;
        if created.remove(rel.to_string_lossy().as_ref()).is_none() {
            return Err("plugins can only delete files they created".to_string());
        }
        workspace_delete_in(&cfg.output_dir, &rel_path)?;
        write_json_map_atomic(&created_files_path(&plugin_id), &created, MAX_STORAGE_BYTES)
    })
    .await?
}

// ---------------------------------------------------------------------------
// Open Loops Bridge
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn plugin_loops_read(
    plugin_id: String,
    app: AppHandle,
) -> Result<crate::loops::OpenLoopsOut, String> {
    let _ = crate::blocking(move || require_enabled_plugin(&plugin_id, Some("loops:read"))).await??;
    crate::loops::open_loops_read(app).await
}

#[tauri::command]
pub async fn plugin_loops_save(
    plugin_id: String,
    body: String,
    expected_body: Option<String>,
    app: AppHandle,
) -> Result<crate::loops::OpenLoopsOut, String> {
    let _ =
        crate::blocking(move || require_enabled_plugin(&plugin_id, Some("loops:write"))).await??;
    crate::loops::open_loops_save(body, expected_body, app).await
}

// ---------------------------------------------------------------------------
// Outbound HTTP Proxy (reqwest, CORS-free, permission-checked redirects)
// ---------------------------------------------------------------------------

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err("invalid base64 character".to_string()),
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

enum PreparedHttpBody {
    Empty,
    Bytes {
        bytes: Vec<u8>,
        default_content_type: Option<String>,
    },
    AudioRaw {
        audio_path: PathBuf,
        mime_type: &'static str,
        _lease: crate::session_files::ProcessingLease,
    },
    AudioMultipart {
        audio_path: PathBuf,
        mime_type: &'static str,
        file_name: String,
        field_name: String,
        fields: BTreeMap<String, String>,
        boundary: String,
        _lease: crate::session_files::ProcessingLease,
    },
}

#[tauri::command]
pub async fn plugin_http_fetch(
    plugin_id: String,
    url: String,
    init: PluginHttpRequest,
    app: AppHandle,
) -> Result<PluginHttpResponse, String> {
    let parsed_url =
        reqwest::Url::parse(&url).map_err(|e| format!("invalid URL '{url}': {e}"))?;

    let app_for_prep = app.clone();
    let url_for_prep = parsed_url.clone();
    let (manifest, method, timeout, headers, prepared_body) = crate::blocking(move || {
        let (cfg, manifest) = require_enabled_plugin(&plugin_id, None)?;
        if !network_permission_allows_url(&manifest.permissions, &url_for_prep) {
            return Err(format!(
                "ERR_PERMISSION_DENIED: plugin '{}' does not have network permission for '{}'",
                manifest.id,
                url_for_prep.host_str().unwrap_or("")
            ));
        }

        let method_str = init
            .method
            .as_deref()
            .unwrap_or("GET")
            .trim()
            .to_ascii_uppercase();
        let method = reqwest::Method::from_bytes(method_str.as_bytes())
            .map_err(|_| format!("unsupported HTTP method '{method_str}'"))?;

        let has_audio_stream =
            init.body_from_call_audio.is_some() || init.multipart_call_audio.is_some();
        let max_timeout = if has_audio_stream { 600_000 } else { 300_000 };
        let timeout_ms = init.timeout_ms.unwrap_or(30_000).clamp(500, max_timeout);

        let prepared = if let Some(call_md_str) = init.body_from_call_audio {
            let state = app_for_prep.state::<AppState>();
            let md = PathBuf::from(&call_md_str);
            let active = state.active_output_path();
            let finalizing = state.finalizing_match(&md);
            let (resolved_md, audio_path, _, mime) = resolve_authorized_call_audio(
                &cfg,
                &plugin_id,
                &md,
                active.as_deref(),
                finalizing.as_deref(),
            )?;
            let lease = crate::session_files::process(&resolved_md).map_err(|e| e.to_string())?;
            PreparedHttpBody::AudioRaw {
                audio_path,
                mime_type: mime,
                _lease: lease,
            }
        } else if let Some(mp) = init.multipart_call_audio {
            let state = app_for_prep.state::<AppState>();
            let md = PathBuf::from(&mp.path);
            let active = state.active_output_path();
            let finalizing = state.finalizing_match(&md);
            let (resolved_md, audio_path, _, mime) = resolve_authorized_call_audio(
                &cfg,
                &plugin_id,
                &md,
                active.as_deref(),
                finalizing.as_deref(),
            )?;
            let lease = crate::session_files::process(&resolved_md).map_err(|e| e.to_string())?;
            let file_name = audio_path
                .file_name()
                .map(|n| n.to_string_lossy().replace('"', ""))
                .unwrap_or_else(|| "audio.m4a".to_string());
            let boundary = format!(
                "----SimstimPluginBoundary{}",
                random_hex_token().unwrap_or_else(|| "7f9c2a".to_string())
            );
            PreparedHttpBody::AudioMultipart {
                audio_path,
                mime_type: mime,
                file_name,
                field_name: mp
                    .field_name
                    .unwrap_or_else(|| "file".to_string())
                    .replace('"', ""),
                fields: mp.fields,
                boundary,
                _lease: lease,
            }
        } else if let Some(raw_body) = init.body {
            let bytes = if init.body_encoding.as_deref() == Some("base64") {
                decode_base64(&raw_body)?
            } else {
                raw_body.into_bytes()
            };
            PreparedHttpBody::Bytes {
                bytes,
                default_content_type: None,
            }
        } else {
            PreparedHttpBody::Empty
        };

        Ok((
            manifest,
            method,
            Duration::from_millis(timeout_ms),
            init.headers.unwrap_or_default(),
            prepared,
        ))
    })
    .await??;

    let client = build_async_http_client(timeout)?;
    let mut current_url = parsed_url;
    let mut current_method = method;
    let plugin_state = app.state::<PluginState>();
    let _long_op = matches!(
        prepared_body,
        PreparedHttpBody::AudioRaw { .. } | PreparedHttpBody::AudioMultipart { .. }
    )
    .then(|| plugin_state.begin_long_op());
    let mut body_slot = Some(prepared_body);
    // Kept for 307/308, which repeat the request with its body.
    let mut replay_bytes = None;
    let mut headers = headers;

    for _hop in 0..=5 {
        let mut req = client.request(current_method.clone(), current_url.clone());
        let mut has_content_type = false;
        for (k, v) in &headers {
            if k.eq_ignore_ascii_case("content-type") {
                has_content_type = true;
            }
            req = req.header(k, v);
        }

        let mut sent_audio = false;
        if let Some(body) = body_slot.take() {
            sent_audio = matches!(
                body,
                PreparedHttpBody::AudioRaw { .. } | PreparedHttpBody::AudioMultipart { .. }
            );
            match body {
                PreparedHttpBody::Empty => {}
                PreparedHttpBody::Bytes {
                    bytes,
                    default_content_type,
                } => {
                    if !has_content_type {
                        if let Some(ct) = default_content_type {
                            req = req.header(reqwest::header::CONTENT_TYPE, ct);
                        }
                    }
                    replay_bytes = Some(bytes.clone());
                    req = req.body(bytes);
                }
                PreparedHttpBody::AudioRaw {
                    audio_path,
                    mime_type,
                    _lease,
                } => {
                    let file = tokio::fs::File::open(&audio_path)
                        .await
                        .map_err(|e| format!("could not open call audio: {e}"))?;
                    let len = file.metadata().await.map(|m| m.len()).ok();
                    if !has_content_type {
                        req = req.header(reqwest::header::CONTENT_TYPE, mime_type);
                    }
                    if let Some(len) = len {
                        req = req.header(reqwest::header::CONTENT_LENGTH, len);
                    }
                    let stream = tokio_util_reader_stream(file, _lease);
                    req = req.body(reqwest::Body::wrap_stream(stream));
                }
                PreparedHttpBody::AudioMultipart {
                    audio_path,
                    mime_type,
                    file_name,
                    field_name,
                    fields,
                    boundary,
                    _lease,
                } => {
                    let mut prefix = Vec::new();
                    for (fk, fv) in fields {
                        let clean_k = fk.replace(['"', '\r', '\n'], "");
                        prefix.extend_from_slice(
                            format!(
                                "--{boundary}\r\nContent-Disposition: form-data; name=\"{clean_k}\"\r\n\r\n{fv}\r\n"
                            )
                            .as_bytes(),
                        );
                    }
                    prefix.extend_from_slice(
                        format!(
                            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{file_name}\"\r\nContent-Type: {mime_type}\r\n\r\n"
                        )
                        .as_bytes(),
                    );
                    let suffix = format!("\r\n--{boundary}--\r\n").into_bytes();
                    let file = tokio::fs::File::open(&audio_path)
                        .await
                        .map_err(|e| format!("could not open call audio: {e}"))?;
                    if let Ok(meta) = file.metadata().await {
                        let total = prefix.len() as u64 + meta.len() + suffix.len() as u64;
                        req = req.header(reqwest::header::CONTENT_LENGTH, total);
                    }
                    req = req.header(
                        reqwest::header::CONTENT_TYPE,
                        format!("multipart/form-data; boundary={boundary}"),
                    );
                    let stream = multipart_file_stream(prefix, file, suffix, _lease);
                    req = req.body(reqwest::Body::wrap_stream(stream));
                }
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| classify_plugin_http_error(&e, &current_url))?;

        if resp.status().is_redirection() {
            if let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            {
                let next_url = current_url
                    .join(loc)
                    .map_err(|e| format!("invalid redirect Location: {e}"))?;
                if !network_permission_allows_url(&manifest.permissions, &next_url) {
                    return Err(format!(
                        "ERR_PERMISSION_DENIED: redirect to '{}' blocked by plugin network permissions",
                        next_url.host_str().unwrap_or("")
                    ));
                }
                if redirect_becomes_get(resp.status(), &current_method) {
                    current_method = reqwest::Method::GET;
                    replay_bytes = None;
                    headers.retain(|k, _| !k.to_ascii_lowercase().starts_with("content-"));
                } else if sent_audio {
                    return Err(
                        "the server redirected the audio upload; use its final URL".to_string()
                    );
                } else if let Some(bytes) = replay_bytes.take() {
                    body_slot = Some(PreparedHttpBody::Bytes {
                        bytes,
                        default_content_type: None,
                    });
                }
                // Credentials belong to the server the plugin addressed.
                if next_url.origin() != current_url.origin() {
                    headers.retain(|k, _| !is_credential_header(k));
                }
                current_url = next_url;
                continue;
            }
        }

        let status = resp.status().as_u16();
        let ok = resp.status().is_success();
        let mut out_headers = HashMap::new();
        for (hk, hv) in resp.headers() {
            if let Ok(val) = hv.to_str() {
                out_headers.insert(hk.as_str().to_ascii_lowercase(), val.to_string());
            }
        }
        let bytes = read_bounded_bytes(resp, MAX_HTTP_RESPONSE_BYTES).await?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        return Ok(PluginHttpResponse {
            status,
            ok,
            headers: out_headers,
            text,
        });
    }

    Err("too many HTTP redirects".to_string())
}

/// The Fetch rules: 303 turns everything but HEAD into GET, 301 and 302 only
/// POST. 307 and 308 always repeat the original request.
fn redirect_becomes_get(status: reqwest::StatusCode, method: &reqwest::Method) -> bool {
    match status.as_u16() {
        303 => method != reqwest::Method::HEAD,
        301 | 302 => method == reqwest::Method::POST,
        _ => false,
    }
}

fn is_credential_header(name: &str) -> bool {
    ["authorization", "cookie", "proxy-authorization"]
        .iter()
        .any(|h| name.eq_ignore_ascii_case(h))
}

fn tokio_util_reader_stream(
    file: tokio::fs::File,
    lease: crate::session_files::ProcessingLease,
) -> impl futures_util::Stream<Item = Result<Vec<u8>, std::io::Error>> + Send + 'static {
    use tokio::io::AsyncReadExt;
    futures_util::stream::unfold((file, Some(lease)), |(mut f, lease)| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(buf), (f, lease)))
            }
            Err(e) => Some((Err(e), (f, None))),
        }
    })
}

fn multipart_file_stream(
    prefix: Vec<u8>,
    file: tokio::fs::File,
    suffix: Vec<u8>,
    lease: crate::session_files::ProcessingLease,
) -> impl futures_util::Stream<Item = Result<Vec<u8>, std::io::Error>> + Send + 'static {
    use tokio::io::AsyncReadExt;
    enum Stage {
        Prefix(Vec<u8>, tokio::fs::File, Vec<u8>),
        File(tokio::fs::File, Vec<u8>),
        Done,
    }
    futures_util::stream::unfold(
        (Stage::Prefix(prefix, file, suffix), Some(lease)),
        |(stage, lease)| async move {
            match stage {
                Stage::Prefix(pre, f, suf) => Some((Ok(pre), (Stage::File(f, suf), lease))),
                Stage::File(mut f, suf) => {
                    let mut buf = vec![0u8; 64 * 1024];
                    match f.read(&mut buf).await {
                        Ok(0) => Some((Ok(suf), (Stage::Done, lease))),
                        Ok(n) => {
                            buf.truncate(n);
                            Some((Ok(buf), (Stage::File(f, suf), lease)))
                        }
                        Err(e) => Some((Err(e), (Stage::Done, None))),
                    }
                }
                Stage::Done => None,
            }
        },
    )
}

fn classify_plugin_http_error(err: &reqwest::Error, url: &reqwest::Url) -> String {
    let host = url.host_str().unwrap_or("host");
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(err);
    while let Some(cur) = source {
        if let Some(io_err) = cur.downcast_ref::<std::io::Error>() {
            if matches!(io_err.raw_os_error(), Some(65 | 51))
                && !matches!(host, "localhost" | "127.0.0.1" | "::1")
            {
                return format!(
                    "macOS blocked the local network connection to {host}. Allow Simstim in System Settings > Privacy & Security > Local Network."
                );
            }
        }
        source = cur.source();
    }
    if err.is_timeout() {
        return format!("HTTP request to {host} timed out");
    }
    format!("HTTP request to {host} failed: {err}")
}

// ---------------------------------------------------------------------------
// AI Completion Bridge (serialized, text-only, reuses configured provider)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn plugin_ai_complete(
    plugin_id: String,
    prompt: String,
    system: Option<String>,
    app: AppHandle,
) -> Result<PluginAiCompletion, String> {
    if prompt.trim().is_empty() {
        return Err("prompt cannot be empty".to_string());
    }
    let total_len = prompt.len() + system.as_ref().map_or(0, String::len);
    if total_len > MAX_AI_PROMPT_BYTES {
        return Err("AI prompt exceeds 512 KB limit".to_string());
    }

    let cfg = crate::blocking({
        let plugin_id = plugin_id.clone();
        move || {
            let (cfg, _) = require_enabled_plugin(&plugin_id, Some("ai:complete"))?;
            Ok::<Config, String>(cfg)
        }
    })
    .await??;

    let state = app.state::<PluginState>();
    let _permit = state
        .ai_semaphore
        .acquire()
        .await
        .map_err(|_| "AI queue closed".to_string())?;
    let _long_op = state.begin_long_op();

    let full_prompt = match system
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(sys) => format!("{sys}\n\n{prompt}"),
        None => prompt,
    };

    let model_label = match cfg
        .enhance_models
        .get(&cfg.enhance_provider)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        Some(m) => format!("{}/{m}", cfg.enhance_provider),
        None => cfg.enhance_provider.clone(),
    };

    let text = crate::blocking(move || crate::enhance::run_configured(&full_prompt)).await??;
    Ok(PluginAiCompletion { text, model_label })
}

#[cfg(test)]
#[path = "plugins_tests.rs"]
mod tests;
