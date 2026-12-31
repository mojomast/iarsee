//! A real Tailcat round trip on one machine. No Internet relay, invitations,
//! persisted keys, user-controlled endpoints, or forwarding of channel traffic.
use anyhow::{Result, ensure};
use iarsee_sdk::{Event, View, serve};
use std::time::{Duration, Instant};
use tailcat_rust::{
    Admission, Client, ClientConfig, Identity, Node, Region, Server, ServerConfig, UdpMode,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// Unmodified upstream test fixture pinned in README.md.
mod relay;
mod wire;

async fn round_trip() -> Result<u128> {
    let (region, _relay) = relay::start_local_relay().await?;
    let identity = Identity::generate();
    let allowed = identity.public_key();
    let server = Server::start(ServerConfig {
        region: Some(region),
        admission: Admission::Only([allowed].into()),
        udp: UdpMode::Disabled,
        ..Default::default()
    })
    .await?;
    let result = async {
        let mut listener = server.listen(4433).await?;
        // The in-memory server just created this loopback region and certificate.
        // Never approve embedded relay addresses received from another user.
        let mut config = ClientConfig::new(server.address()).approve_embedded();
        config.identity = identity;
        config.udp = UdpMode::Disabled;
        let client = Client::connect(config).await?;
        let result = async {
            let mut out = client.dial(listener.port()).await?;
            let mut incoming = listener.accept().await?;
            ensure!(incoming.peer_key() == allowed && out.peer_key() == server.public_key());
            drop(listener);
            let start = Instant::now();
            out.write_all(b"iarsee:ping").await?;
            let mut packet = [0; 11];
            incoming.read_exact(&mut packet).await?;
            ensure!(&packet == b"iarsee:ping");
            incoming.write_all(b"iarsee:pong").await?;
            out.read_exact(&mut packet).await?;
            ensure!(&packet == b"iarsee:pong");
            Ok::<_, anyhow::Error>(start.elapsed().as_micros())
        }
        .await;
        client.close().await?;
        result
    }
    .await;
    server.close().await?;
    result
}

fn main() -> std::io::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut last = None;
    let mut count = 0;
    serve(|event| {
        let mut failed = false;
        let mut share = false;
        if let Event::Action { label } = event {
            match label.as_str() {
                "Ping" => {
                    last = rt.block_on(async {
                        tokio::time::timeout(Duration::from_secs(2), round_trip())
                            .await
                            .ok()?
                            .ok()
                    });
                    if last.is_some() {
                        count += 1;
                    } else {
                        failed = true;
                    }
                }
                "Share" => share = true,
                "Clear" => {
                    count = 0;
                    last = None;
                }
                _ => {}
            }
        }
        let view = View::new()
            .line("Tailcat beacon  /  Rust 0.2.2")
            .line("Two local peers  >  private relay  >  reply")
            .line("No Internet traffic. No channel data sent.");
        if let Some(us) = last {
            let view = view.line(format!("Verified replies: {count}   ·   Last: {us} µs"));
            if share {
                view.draft(format!(
                    "Tailcat loopback: {count} verified replies. Last ping: {us} µs."
                ))
            } else {
                view
            }
        } else if failed {
            view.line("Local test failed or timed out. Try Ping again.")
        } else {
            view.line("Press Ping to open a one-shot encrypted stream.")
        }
    })
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn private_tailcat_stream_on_windows() {
        tokio::time::timeout(std::time::Duration::from_secs(10), super::round_trip())
            .await
            .unwrap()
            .unwrap();
    }
}
