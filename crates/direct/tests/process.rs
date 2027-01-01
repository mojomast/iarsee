use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use iarsee_direct::{inspect, join, Device, Host};
use std::{
    io::{BufRead, BufReader, Write},
    net::Ipv4Addr,
    process::{Command, Stdio},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn child() {
    let role = match std::env::var("IARSEE_DIRECT_TEST_CHILD") {
        Ok(v) => v,
        Err(_) => return,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let device = Device::generate().unwrap();
        let mut line = String::new();
        if role == "guest" {
            println!("CARD:{}", device.card());
            std::io::stdout().flush().unwrap();
            std::io::stdin().read_line(&mut line).unwrap();
            let mut channel = join(&device, line.trim()).await.unwrap();
            channel.write_all(b"ping").await.unwrap();
            let mut response = [0; 4];
            channel.read_exact(&mut response).await.unwrap();
            assert_eq!(&response, b"pong");
        } else {
            std::io::stdin().read_line(&mut line).unwrap();
            let host = Host::bind(&device, Ipv4Addr::LOCALHOST, line.trim())
                .await
                .unwrap();
            println!("INVITE:{}", host.invitation());
            std::io::stdout().flush().unwrap();
            let mut channel = host.accept().await.unwrap();
            let mut request = [0; 4];
            channel.read_exact(&mut request).await.unwrap();
            assert_eq!(&request, b"ping");
            channel.write_all(b"pong").await.unwrap();
        }
    });
}

fn read_marker(reader: &mut impl BufRead, marker: &str) -> String {
    loop {
        let mut line = String::new();
        assert_ne!(
            reader.read_line(&mut line).unwrap(),
            0,
            "child exited before marker"
        );
        if let Some(pos) = line.find(marker) {
            return line[pos + marker.len()..].trim().to_owned();
        }
    }
}

#[test]
fn separate_processes() {
    let spawn = |role| {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child", "--nocapture"])
            .env("IARSEE_DIRECT_TEST_CHILD", role)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut guest = spawn("guest");
    let mut host = spawn("host");
    let mut guest_out = BufReader::new(guest.stdout.take().unwrap());
    let mut host_out = BufReader::new(host.stdout.take().unwrap());
    let card = read_marker(&mut guest_out, "CARD:");
    writeln!(host.stdin.as_mut().unwrap(), "{card}").unwrap();
    let invitation = read_marker(&mut host_out, "INVITE:");
    assert!(inspect(&invitation).is_ok());
    writeln!(guest.stdin.as_mut().unwrap(), "{invitation}").unwrap();
    assert!(guest.wait().unwrap().success());
    assert!(host.wait().unwrap().success());
}

#[tokio::test]
async fn reject_invalid_inputs() {
    let device = Device::generate().unwrap();
    let other = Device::generate().unwrap();
    assert_eq!(
        iarsee_direct::fingerprint(&device.card()).unwrap(),
        device.fingerprint()
    );
    assert!(iarsee_direct::fingerprint("!").is_err());
    assert!(
        Host::bind(&device, Ipv4Addr::new(8, 8, 8, 8), &other.card())
            .await
            .is_err()
    );
    let host = Host::bind(&device, Ipv4Addr::LOCALHOST, &other.card())
        .await
        .unwrap();
    assert!(join(&device, &host.invitation()).await.is_err());
    assert!(inspect(&"x".repeat(9000)).is_err());
    assert!(Host::bind(&device, Ipv4Addr::LOCALHOST, &device.card())
        .await
        .is_err());
    assert!(
        iarsee_direct::fingerprint(device.card().strip_prefix("iarsee-device-v1.").unwrap())
            .is_err()
    );
    assert!(inspect(host.invitation().strip_prefix("iarsee-room-v1.").unwrap()).is_err());
}

fn edit_invitation(invitation: &str, change: impl FnOnce(&mut serde_json::Value)) -> String {
    let data = URL_SAFE_NO_PAD
        .decode(invitation.strip_prefix("iarsee-room-v1.").unwrap())
        .unwrap();
    let mut value = serde_json::from_slice(&data).unwrap();
    change(&mut value);
    format!(
        "iarsee-room-v1.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&value).unwrap())
    )
}

#[test]
fn identity_restore_validates_key() {
    let first = Device::generate().unwrap();
    let second = Device::generate().unwrap();
    let exported = first.export();
    let restored = Device::restore(&exported).unwrap();
    assert_eq!(first.fingerprint(), restored.fingerprint());
    let mut mixed = first.export();
    let other = second.export();
    let header = b"iarsee-key-v1\0".len();
    let first_len = u32::from_be_bytes(mixed[header..header + 4].try_into().unwrap()) as usize;
    let second_len = u32::from_be_bytes(other[header..header + 4].try_into().unwrap()) as usize;
    mixed.truncate(header + 4 + first_len);
    mixed.extend_from_slice(&other[header + 4 + second_len..]);
    assert!(Device::restore(&mixed).is_err());
    assert!(Device::restore(b"bad").is_err());
}

#[tokio::test]
async fn expiration_recipient_and_reuse() {
    let server = Device::generate().unwrap();
    let guest = Device::generate().unwrap();
    let outsider = Device::generate().unwrap();
    let host = Host::bind(&server, Ipv4Addr::LOCALHOST, &guest.card())
        .await
        .unwrap();
    let invitation = host.invitation();
    let expired = edit_invitation(&invitation, |v| v["expires"] = 1.into());
    assert!(inspect(&expired).is_err());
    assert!(join(&guest, &expired).await.is_err());
    assert!(join(&outsider, &invitation).await.is_err());
    let (accepted, joined) = tokio::join!(host.accept(), join(&guest, &invitation));
    assert!(accepted.is_ok());
    assert!(joined.is_ok());
    assert!(join(&guest, &invitation).await.is_err());
}

#[tokio::test]
async fn stale_invitation_cannot_reach_new_listener() {
    let server = Device::generate().unwrap();
    let guest = Device::generate().unwrap();
    let old = Host::bind(&server, Ipv4Addr::LOCALHOST, &guest.card())
        .await
        .unwrap();
    let old_invite = old.invitation();
    drop(old);
    let new = Host::bind(&server, Ipv4Addr::LOCALHOST, &guest.card())
        .await
        .unwrap();
    let new_invite = new.invitation();
    assert_ne!(old_invite, new_invite);
    let new_address = inspect(&new_invite).unwrap().0.to_string();
    let redirected = edit_invitation(&old_invite, |v| v["address"] = new_address.into());
    let (accepted, joined) = tokio::join!(new.accept(), join(&guest, &redirected));
    assert!(accepted.is_err());
    assert!(joined.is_err());
}
