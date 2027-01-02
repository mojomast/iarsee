use super::*;
use image::{ImageFormat, ImageReader, Limits};
use reqwest::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE};
use std::{
    borrow::Cow,
    collections::VecDeque,
    io::Cursor,
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
use url::{Host, Url};

const PER_MESSAGE: usize = 4;
const RECENT: usize = 10;
const SCAN_LINES: usize = 300;
const URL_BYTES: usize = 2_048;
const CACHE_SIZE: usize = 16;
const ADDRESSES: usize = 32;
const BODY_BYTES: usize = 4 * 1024 * 1024;
const SOURCE_EDGE: u32 = 2_048;
const PREVIEW_WIDTH: u32 = 320;
const PREVIEW_HEIGHT: u32 = 180;
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    key: Key,
    connection: u64,
    buffer: String,
    url: Url,
}

impl Target {
    pub(super) fn new(ws: &Workspace, key: Key, url: Url) -> Self {
        Self {
            key,
            connection: ws.links[key.0].connection_id(),
            buffer: ws.buffer(key).name.clone(),
            url,
        }
    }

    fn current(&self, ws: &Workspace) -> bool {
        !ws.hidden.contains(&self.key)
            && ws.links.get(self.key.0).is_some_and(|link| {
                link.connection_id() == self.connection
                    && link
                        .session
                        .buffers
                        .get(self.key.1)
                        .is_some_and(|buffer| buffer.name == self.buffer)
            })
    }
}

#[derive(Clone)]
pub(super) enum Action {
    Review(Target),
    Back,
    Copy,
    Open,
    Preview,
    Clear,
}

#[derive(Clone)]
pub(super) struct Preview {
    pub(super) image: Arc<RenderImage>,
    pub(super) width: u32,
    pub(super) height: u32,
}

pub(super) struct Links {
    selected: Option<Target>,
    recent: Vec<Target>,
    previews: VecDeque<(Target, Preview)>,
    status: &'static str,
    job: Option<tokio::task::AbortHandle>,
    generation: u64,
    decoder: Arc<tokio::sync::Semaphore>,
}

impl Links {
    pub(super) fn new(_: &mut Window, _: &mut Context<Iarsee>) -> Self {
        Self {
            selected: None,
            recent: Vec::new(),
            previews: VecDeque::new(),
            status: "",
            job: None,
            generation: 0,
            decoder: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }

    pub(super) fn preview(&self, target: &Target) -> Option<&Preview> {
        self.previews
            .iter()
            .find_map(|(key, preview)| (key == target).then_some(preview))
    }

    pub(super) fn cancel(&mut self) {
        if let Some(job) = self.job.take() {
            job.abort();
        }
        self.generation = self.generation.wrapping_add(1);
    }
}

impl Drop for Links {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Iarsee {
    pub(super) fn open_links(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.links.cancel();
        let key = self.ws.active;
        let mut recent = Vec::new();
        for line in self.ws.buffer(key).lines.iter().rev().take(SCAN_LINES) {
            for url in message_urls(line) {
                let target = Target::new(&self.ws, key, url);
                if !recent.contains(&target) {
                    recent.push(target);
                }
                if recent.len() == RECENT {
                    break;
                }
            }
            if recent.len() == RECENT {
                break;
            }
        }
        self.links.recent = recent;
        self.links.selected = None;
        self.links.status = "";
    }

    pub(super) fn link_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Action::Review(target) = action {
            if target.current(&self.ws) {
                if self.overlay != Some(Overlay::Links) {
                    self.open(Overlay::Links, window, cx);
                }
                self.links.cancel();
                self.links.selected = Some(target);
                self.links.status = "";
                cx.notify();
            }
            return;
        }
        if self.overlay != Some(Overlay::Links) {
            return;
        }
        match action {
            Action::Review(_) => {}
            Action::Back => {
                self.links.cancel();
                self.links.selected = None;
                self.links.status = "";
            }
            Action::Clear => {
                self.links.cancel();
                let previews = std::mem::take(&mut self.links.previews);
                for (target, preview) in previews {
                    cx.drop_image(preview.image, Some(window));
                    self.remeasure_link_rows(&target, cx);
                }
                self.links.status = "Previews cleared.";
            }
            Action::Copy | Action::Open | Action::Preview => {
                let Some(target) = self.links.selected.clone().filter(|t| t.current(&self.ws))
                else {
                    return;
                };
                match action {
                    Action::Copy => {
                        cx.write_to_clipboard(ClipboardItem::new_string(target.url.to_string()));
                        self.links.status = "Link copied.";
                    }
                    Action::Open | Action::Preview => {
                        self.request_link(target, matches!(action, Action::Preview), window, cx);
                    }
                    _ => {}
                }
            }
        }
        cx.notify();
    }

    fn remeasure_link_rows(&self, target: &Target, cx: &mut Context<Self>) {
        let Some(scroller) = self
            .scrolls
            .get(&target.key)
            .filter(|_| target.current(&self.ws))
        else {
            return;
        };
        scroller.update(cx, |state, cx| {
            for (index, line) in self.ws.buffer(target.key).lines.iter().enumerate() {
                if message_urls(line).contains(&target.url) {
                    state.remeasure_items(index..index + 1, cx);
                }
            }
        });
    }

    fn request_link(
        &mut self,
        target: Target,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.links.job.is_some() || (preview && self.links.preview(&target).is_some()) {
            return;
        }
        let url = target.url.clone();
        let decoder = self.links.decoder.clone();
        let task = self.runtime.spawn(async move {
            let result = tokio::time::timeout(TIMEOUT, async {
                let addresses = public_addresses(&url).await?;
                if preview {
                    fetch_preview(url, &addresses, decoder).await.map(Some)
                } else {
                    Ok(None)
                }
            })
            .await;
            result.unwrap_or(Err("The link request timed out."))
        });
        self.links.job = Some(task.abort_handle());
        self.links.status = if preview {
            "Loading image…"
        } else {
            "Checking destination…"
        };
        let generation = self.links.generation;
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await.unwrap_or(Err("The link request stopped."));
            Self::update_host(&weak, cx, |this, window, cx| {
                if this.links.generation != generation {
                    return;
                }
                this.links.job = None;
                let selected = this.overlay == Some(Overlay::Links)
                    && this.links.selected.as_ref() == Some(&target)
                    && target.current(&this.ws);
                let status = match result {
                    Ok(Some(preview)) if target.current(&this.ws) => {
                        this.remeasure_link_rows(&target, cx);
                        if this.links.previews.len() == CACHE_SIZE
                            && let Some((evicted, image)) = this.links.previews.pop_front()
                        {
                            cx.drop_image(image.image, Some(window));
                            this.remeasure_link_rows(&evicted, cx);
                        }
                        this.links.previews.push_back((target.clone(), preview));
                        "Image shown in the timeline."
                    }
                    Ok(None) if selected => {
                        cx.open_url(target.url.as_str());
                        "Sent to your browser."
                    }
                    Ok(_) => "",
                    Err(error) => error,
                };
                if selected {
                    this.links.status = status;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn links_panel(&self, cx: &Context<Self>) -> Div {
        let t = &self.ws.theme;
        let note = |text: &'static str| {
            div()
                .text_size(px(12.))
                .text_color(rgb(t.muted))
                .child(text)
        };
        let button = |label: &'static str, action| {
            self.tap(label, Choice::Link(action), cx)
                .px_2()
                .py_1()
                .border_1()
                .border_color(rgb(t.border))
                .child(label)
        };
        let mut panel = col().gap_2();
        if let Some(target) = self.links.selected.as_ref().filter(|t| t.current(&self.ws)) {
            panel = panel
                .child(tag(
                    target.url.host_str().unwrap_or_default().to_owned(),
                    t.accent,
                ))
                .child(
                    div()
                        .id("reviewed-url")
                        .overflow_x_scroll()
                        .p_2()
                        .bg(rgb(t.bg))
                        .font_family("Geist")
                        .whitespace_nowrap()
                        .child(
                            div()
                                .flex_none()
                                .child(Label::new(target.url.to_string()).selectable(true)),
                        ),
                )
                .child(note(
                    "Open checks the destination, then hands the link to your browser.",
                ))
                .child(note(
                    "Load image sends this URL to the site and shares your IP address.",
                ))
                .child(
                    row()
                        .flex_wrap()
                        .gap_2()
                        .child(button("Back", Action::Back))
                        .child(button("Copy link", Action::Copy))
                        .when(self.links.job.is_none(), |row| {
                            row.child(button("Open in browser", Action::Open))
                                .when(self.links.preview(target).is_none(), |row| {
                                    row.child(button("Load image", Action::Preview))
                                })
                        }),
                );
        } else {
            panel = panel
                .child(note("Review a link before opening it or loading an image."))
                .when(self.links.recent.is_empty(), |panel| {
                    panel.child(note("No recent HTTPS links in this conversation."))
                })
                .children(self.links.recent.iter().enumerate().map(|(index, target)| {
                    self.tap(
                        ("recent-link", index),
                        Choice::Link(Action::Review(target.clone())),
                        cx,
                    )
                    .min_w_0()
                    .px_2()
                    .py_1()
                    .child(div().truncate().child(target.url.to_string()))
                }));
        }
        panel
            .when(!self.links.status.is_empty(), |panel| {
                panel.child(note(self.links.status))
            })
            .when(
                self.links.job.is_some() || !self.links.previews.is_empty(),
                |panel| panel.child(row().child(button("Clear previews", Action::Clear))),
            )
    }
}

pub(super) fn message_urls(line: &Line) -> Vec<Url> {
    if matches!(line.kind, Kind::Chat | Kind::Action | Kind::Notice) {
        extract(&line.text)
    } else {
        Vec::new()
    }
}

fn extract(text: &str) -> Vec<Url> {
    // Parse IRC styling first so the link matches what the message shows.
    if !text.as_bytes().contains(&b':') {
        return Vec::new();
    }
    let text = if text.chars().any(char::is_control) {
        Cow::Owned(
            formatting::parse(text)
                .into_iter()
                .map(|span| span.text)
                .collect(),
        )
    } else {
        Cow::Borrowed(text)
    };
    let mut links = Vec::new();
    for word in text.split_whitespace() {
        if word.len() > URL_BYTES + 16 {
            continue;
        }
        let word = word.trim_start_matches(['<', '(', '[', '{', '"', '\'', '“', '‘']);
        let mut candidate =
            word.trim_end_matches(['>', '.', ',', '!', '?', ';', ':', '"', '\'', '”', '’']);
        for _ in 0..16 {
            let (open, close) = match candidate.as_bytes().last() {
                Some(b')') => ('(', ')'),
                Some(b']') => ('[', ']'),
                Some(b'}') => ('{', '}'),
                _ => break,
            };
            if candidate.matches(close).count() <= candidate.matches(open).count() {
                break;
            }
            candidate =
                candidate[..candidate.len() - 1].trim_end_matches(['.', ',', '!', '?', ';', ':']);
        }
        if let Some(url) = safe_url(candidate)
            && !links.contains(&url)
        {
            links.push(url);
            if links.len() == PER_MESSAGE {
                break;
            }
        }
    }
    links
}

fn safe_url(text: &str) -> Option<Url> {
    const SCHEME: &str = "https://";
    if text.len() > URL_BYTES
        || !text.get(..SCHEME.len())?.eq_ignore_ascii_case(SCHEME)
        || text.chars().any(|ch| {
            ch.is_whitespace()
                || crate::plugins::unsafe_display_char(ch)
                || matches!(ch, '\\' | '<' | '>' | '"' | '`')
        })
    {
        return None;
    }
    let authority = text[SCHEME.len()..].split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains(['@', '%']) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    if url.port().is_some() || url.as_str().len() > URL_BYTES {
        return None;
    }
    let allowed = match url.host()? {
        Host::Ipv4(ip) => public_ip(ip.into()),
        Host::Ipv6(ip) => public_ip(ip.into()),
        Host::Domain(host) => {
            let mut labels = host.split('.');
            host.contains('.')
                && labels.clone().all(|label| {
                    !label.is_empty()
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
                })
                && !matches!(
                    labels.next_back()?,
                    "localhost"
                        | "local"
                        | "internal"
                        | "lan"
                        | "home"
                        | "onion"
                        | "test"
                        | "invalid"
                )
                && !host.ends_with(".home.arpa")
        }
    };
    allowed.then_some(url)
}

fn public_ip(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            // Global unicast only; reject transition, special-purpose and documentation ranges.
            matches!(first, 0x2000..=0x3fff)
                && !matches!(
                    (first, second),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002 | 0x3fff, _)
                )
        }
    }
}

async fn public_addresses(url: &Url) -> Result<Vec<SocketAddr>, &'static str> {
    let addresses = match url.host().ok_or("The URL has no host.")? {
        Host::Ipv4(ip) => vec![SocketAddr::new(ip.into(), 443)],
        Host::Ipv6(ip) => vec![SocketAddr::new(ip.into(), 443)],
        Host::Domain(host) => {
            // A trailing dot suppresses DNS search suffixes. TLS still uses the URL host.
            tokio::net::lookup_host((format!("{host}."), 443))
                .await
                .map_err(|_| "Could not resolve the link host.")?
                .take(ADDRESSES + 1)
                .collect()
        }
    };
    if addresses.is_empty()
        || addresses.len() > ADDRESSES
        || addresses.iter().any(|addr| !public_ip(addr.ip()))
    {
        return Err("The link did not resolve exclusively to public addresses.");
    }
    Ok(addresses)
}

async fn fetch_preview(
    mut url: Url,
    addresses: &[SocketAddr],
    decoder: Arc<tokio::sync::Semaphore>,
) -> Result<Preview, &'static str> {
    let mut client = reqwest::Client::builder()
        .use_rustls_tls()
        .https_only(true)
        .http1_only()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .timeout(TIMEOUT);
    if let Some(Host::Domain(host)) = url.host() {
        // Connect to exactly the checked addresses; keep the original Host and TLS name.
        client = client.resolve_to_addrs(host, addresses);
    }
    let client = client
        .build()
        .map_err(|_| "Could not start the HTTPS client.")?;
    url.set_fragment(None);
    let mut response = client
        .get(url)
        .header(ACCEPT, "image/png, image/jpeg, image/gif, image/webp")
        .header(ACCEPT_ENCODING, "identity")
        .send()
        .await
        .map_err(|_| "Could not reach the image over HTTPS.")?;
    if response.status().is_redirection() {
        return Err("Image redirects are blocked.");
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err("The site did not return an image.");
    }
    let headers = response.headers();
    if headers
        .get_all(CONTENT_ENCODING)
        .iter()
        .any(|value| value != "identity")
    {
        return Err("Compressed HTTP responses are not accepted.");
    }
    let format = match headers
        .get(CONTENT_TYPE)
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("image/png") => ImageFormat::Png,
        Some("image/jpeg") => ImageFormat::Jpeg,
        Some("image/gif") => ImageFormat::Gif,
        Some("image/webp") => ImageFormat::WebP,
        _ => return Err("Only PNG, JPEG, GIF and WebP images can be previewed."),
    };
    if response
        .content_length()
        .is_some_and(|size| size > BODY_BYTES as u64)
    {
        return Err("The image exceeds 4 MiB.");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "The image download was interrupted.")?
    {
        if chunk.len() > BODY_BYTES - bytes.len() {
            return Err("The image exceeds 4 MiB.");
        }
        bytes.extend_from_slice(&chunk);
    }
    // Cancelling the async request cannot stop a codec already executing.
    // Keep the slot until that decode actually exits.
    let permit = decoder
        .try_acquire_owned()
        .map_err(|_| "An image is still being decoded. Try again.")?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        decode_preview(&bytes, format)
    })
    .await
    .map_err(|_| "Could not decode the image.")?
}

fn decode_preview(bytes: &[u8], format: ImageFormat) -> Result<Preview, &'static str> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "Could not identify the image.")?;
    if reader.format() != Some(format) {
        return Err("The image does not match its advertised format.");
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(SOURCE_EDGE);
    limits.max_image_height = Some(SOURCE_EDGE);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "The image is invalid or exceeds the preview limits.")?;
    let mut pixels = if image.width() > PREVIEW_WIDTH || image.height() > PREVIEW_HEIGHT {
        image.thumbnail(PREVIEW_WIDTH, PREVIEW_HEIGHT).into_rgba8()
    } else {
        image.into_rgba8()
    };
    let (width, height) = pixels.dimensions();
    for pixel in pixels.pixels_mut() {
        // GPUI uses BGRA frames.
        pixel.0.swap(0, 2);
    }
    Ok(Preview {
        image: Arc::new(RenderImage::new([image::Frame::new(pixels)])),
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    #[test]
    fn extracts_wrapped_and_formatted_urls_without_changing_message_text() {
        let urls = extract(
            "see (\x02HTTPS://Example.com/a_(b)\x02), <https://example.com/p?q=1#part>; \
             https://example.com/a_(b) and http://example.com",
        );
        assert_eq!(
            urls.iter().map(Url::as_str).collect::<Vec<_>>(),
            [
                "https://example.com/a_(b)",
                "https://example.com/p?q=1#part"
            ]
        );
    }

    #[test]
    fn rejects_ambiguous_or_nonpublic_destinations() {
        for url in [
            "file:///C:/secret.png",
            "http://example.com/",
            "https:///example.com/",
            "https://@example.com/",
            "https://example.com@127.0.0.1/",
            "https://example.com\\@127.0.0.1/",
            "https://%65xample.com/",
            "https://example.com:8443/",
            "https://local/",
            "https://printer.home.arpa/",
            "https://127.1/",
            "https://2130706433/",
            "https://0x7f000001/",
            "https://169.254.169.254/",
            "https://[::ffff:127.0.0.1]/",
            "https://[2002:7f00:1::]/",
            "https://example.com/\u{202e}x",
        ] {
            assert!(safe_url(url).is_none(), "{url}");
        }
        assert!(safe_url("https://example.com:443/").is_some());
        assert!(safe_url("https://[2606:4700::1111]/").is_some());
        let long = format!("https://example.com/{}", "x".repeat(URL_BYTES));
        assert!(safe_url(&long).is_none());
    }

    #[test]
    fn blocks_nonpublic_dns_answers() {
        for address in [
            "0.0.0.0",
            "10.0.0.1",
            "100.127.255.254",
            "172.31.0.1",
            "192.0.2.1",
            "198.19.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "64:ff9b::c0a8:1",
            "fc00::1",
            "fe80::1",
            "2001:db8::1",
            "3fff::1",
        ] {
            assert!(!public_ip(address.parse().unwrap()), "{address}");
        }
        assert!(public_ip("93.184.216.34".parse().unwrap()));
        assert!(public_ip("2606:4700::1111".parse().unwrap()));
    }

    #[test]
    fn image_format_dimensions_and_thumbnail_are_bounded() {
        let png = |width, height| {
            let image = image::DynamicImage::new_rgba8(width, height);
            let mut bytes = Cursor::new(Vec::new());
            image.write_to(&mut bytes, ImageFormat::Png).unwrap();
            bytes.into_inner()
        };
        let bytes = png(640, 360);
        let preview = decode_preview(&bytes, ImageFormat::Png).unwrap();
        assert_eq!(
            (preview.width, preview.height),
            (PREVIEW_WIDTH, PREVIEW_HEIGHT)
        );
        assert!(decode_preview(&bytes, ImageFormat::WebP).is_err());
        assert!(decode_preview(&png(SOURCE_EDGE + 1, 1), ImageFormat::Png).is_err());
    }
}
