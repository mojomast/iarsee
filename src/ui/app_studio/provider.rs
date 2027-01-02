//! Optional, stateless Studio transport. See docs/renaissance-providers.md.
//! Only a host action may start a request. Drop the future or abort the
//! enclosing Tokio task to cancel; there is no detached generation worker.
use iarsee_studio::Project;
use reqwest::{Client, Url, header, redirect};
use serde::Deserialize;
use std::time::Duration;

mod layout;
mod stream;
#[cfg(test)]
mod tests;

const MAX_RESPONSE: usize = 256 * 1024;
const TOO_LARGE: &str = "Provider response exceeded 256 KiB.";
const INVALID: &str = "Unexpected provider response. Check model and structured output support.";
const ADDRESS: &str = "Use a numeric loopback HTTP address or an HTTPS origin ending in /v1.";
const TIMEOUT: &str = "Provider timed out. Check model availability and try again.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Context {
    #[default]
    None,
    Appearance,
    Controls,
    All,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Endpoint {
    base: Url,
    local: bool,
}

impl Endpoint {
    /// Require canonical input, so URL normalization cannot silently switch
    /// hosts, strip credentials, or resolve dot segments during consent.
    pub(crate) fn parse(base: &str) -> Result<Self, &'static str> {
        if base.len() > 512 || !base.is_ascii() || base.contains(['@', '?', '#', '\\', '%']) {
            return Err(ADDRESS);
        }
        let base = base.strip_suffix('/').unwrap_or(base);
        let url = Url::parse(base).map_err(|_| ADDRESS)?;
        if url.as_str() != base || url.path() != "/v1" || url.port() == Some(0) {
            return Err(ADDRESS);
        }
        let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
        match url.scheme() {
            "http" if local && url.port().is_some() => {}
            "https" if url.host_str().is_some() => {}
            _ => return Err(ADDRESS),
        }
        Ok(Self { base: url, local })
    }

    pub(crate) fn as_str(&self) -> &str {
        self.base.as_str()
    }

    pub(crate) fn is_local(&self) -> bool {
        self.local
    }

    fn valid_model(&self, model: &str) -> bool {
        !model.is_empty()
            && model.len() <= 192
            && model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-+:/@".contains(&c))
            && !model.starts_with('/')
            && !model.contains("..")
            && !model.contains("://")
            && !(self.local && model.to_ascii_lowercase().contains("cloud"))
    }

    /// Connection and discovery check only. Never infer generation support
    /// from a listing; model capabilities vary within the same server.
    pub(crate) async fn models(&self, key: Option<&str>) -> Result<Vec<String>, &'static str> {
        #[derive(Deserialize)]
        struct Listing {
            data: Vec<Model>,
        }
        #[derive(Deserialize)]
        struct Model {
            id: String,
        }
        let bytes = self.request(None, key).await?;
        let listing: Listing = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        let mut ids = Vec::new();
        for model in listing.data {
            if self.valid_model(&model.id) && !ids.contains(&model.id) {
                ids.push(model.id);
                if ids.len() == 256 {
                    break;
                }
            }
        }
        Ok(ids)
    }

    /// An explicit, potentially billable capability test using a fixed prompt.
    pub(crate) async fn test(&self, model: &str, key: Option<&str>) -> Result<(), &'static str> {
        let base = iarsee_studio::bundled_project();
        self.generate(
            model,
            "Design a sample poll about fruit.",
            &base,
            Context::None,
            key,
        )
        .await
        .map(|_| ())
    }

    /// Exact body for review. Headers, in particular authorization, are absent.
    pub(crate) fn preview(
        &self,
        model: &str,
        prompt: &str,
        base: &Project,
        context: Context,
    ) -> Result<String, &'static str> {
        self.body(model, prompt, base, context, false)
    }

    pub(crate) fn preview_stream(
        &self,
        model: &str,
        prompt: &str,
        base: &Project,
        context: Context,
    ) -> Result<String, &'static str> {
        self.body(model, prompt, base, context, true)
    }

    fn body(
        &self,
        model: &str,
        prompt: &str,
        base: &Project,
        context: Context,
        streaming: bool,
    ) -> Result<String, &'static str> {
        if !self.valid_model(model) {
            return Err("Select a supported model ID. Cloud models are excluded on loopback.");
        }
        layout::request(model, prompt, base, context, self.local, streaming)
    }

    /// The caller supplies an explicitly selected canvas and protected-host
    /// credential per call. No user state, environment or token cache is read.
    pub(crate) async fn generate(
        &self,
        model: &str,
        prompt: &str,
        base: &Project,
        context: Context,
        key: Option<&str>,
    ) -> Result<Project, &'static str> {
        let body = self.preview(model, prompt, base, context)?;
        let bytes = self.request(Some(body), key).await?;
        layout::candidate(&bytes, base)
    }

    /// Progress is cumulative UTF-8 content bytes and nonempty content deltas.
    /// Only a completely terminated and validated stream yields a project.
    pub(crate) async fn generate_stream(
        &self,
        model: &str,
        prompt: &str,
        base: &Project,
        context: Context,
        key: Option<&str>,
        progress: impl FnMut(usize, usize) + Send,
    ) -> Result<Project, &'static str> {
        let body = self.preview_stream(model, prompt, base, context)?;
        let (request, deadline) = self.prepare(Some(body), key, "text/event-stream")?;
        let text = tokio::time::timeout(deadline, stream::receive(request, progress))
            .await
            .map_err(|_| TIMEOUT)??;
        layout::from_text(&text, base)
    }

    async fn request(
        &self,
        body: Option<String>,
        key: Option<&str>,
    ) -> Result<Vec<u8>, &'static str> {
        let (request, deadline) = self.prepare(body, key, "application/json")?;
        tokio::time::timeout(deadline, receive(request))
            .await
            .map_err(|_| TIMEOUT)?
    }

    fn prepare(
        &self,
        body: Option<String>,
        key: Option<&str>,
        accept: &'static str,
    ) -> Result<(reqwest::RequestBuilder, Duration), &'static str> {
        let deadline = Duration::from_secs(if body.is_some() { 90 } else { 12 });
        let client = Client::builder()
            .redirect(redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .connect_timeout(Duration::from_secs(5))
            .timeout(deadline)
            .build()
            .map_err(|_| "Cannot initialize provider transport.")?;
        let mut request = match body {
            Some(body) => client
                .post(format!("{}/chat/completions", self.as_str()))
                .header(header::CONTENT_TYPE, "application/json")
                .body(body),
            None => client.get(format!("{}/models", self.as_str())),
        };
        const AUTH: &str = "Supply an endpoint-specific credential from the protected host.";
        if let Some(key) = key {
            if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(AUTH);
            }
            let bearer = zeroize::Zeroizing::new(format!("Bearer {key}"));
            let mut value = header::HeaderValue::from_bytes(bearer.as_bytes()).map_err(|_| AUTH)?;
            value.set_sensitive(true);
            request = request.header(header::AUTHORIZATION, value);
        } else if !self.local {
            return Err(AUTH);
        }
        let request = request
            .header(header::ACCEPT, accept)
            .header(header::ACCEPT_ENCODING, "identity");
        Ok((request, deadline))
    }
}

fn transport(error: reqwest::Error) -> &'static str {
    if error.is_timeout() {
        TIMEOUT
    } else {
        "Provider connection failed or response was interrupted."
    }
}

async fn open(request: reqwest::RequestBuilder) -> Result<reqwest::Response, &'static str> {
    let response = request.send().await.map_err(transport)?;
    match response.status().as_u16() {
        200 => {}
        401 | 403 => return Err("Provider denied access. Check the protected credential."),
        429 => return Err("Provider rate limit reached. Try again later."),
        300..=399 => return Err("Provider redirects are disabled."),
        400 | 404 | 422 => return Err("Check the API base, model and JSON schema support."),
        _ => return Err("Provider request failed."),
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE as u64)
    {
        return Err(TOO_LARGE);
    }
    if response
        .headers()
        .get(header::CONTENT_ENCODING)
        .is_some_and(|v| v != "identity")
    {
        return Err(INVALID);
    }
    Ok(response)
}

async fn receive(request: reqwest::RequestBuilder) -> Result<Vec<u8>, &'static str> {
    let mut response = open(request).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if chunk.len() > MAX_RESPONSE - bytes.len() {
            return Err(TOO_LARGE);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
