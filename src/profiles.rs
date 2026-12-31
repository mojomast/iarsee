use std::net::{Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};

pub(crate) const PREFERENCE: &str = "server_profiles";
pub(crate) const MAX_PROFILES: usize = 32;
const MAX_JSON_BYTES: usize = 128 * 1024;
const MAX_CHANNELS: usize = 16;
const NICK_SPECIAL: &str = "[]\\`_^{|}";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub nick: String,
    pub channels: Vec<String>,
    #[serde(default)]
    pub account: String,
}

impl Profile {
    pub fn validate(&self) -> Result<(), String> {
        self.validated_host().map(|_| ())
    }

    fn validated_host(&self) -> Result<String, String> {
        let host = canonical_host(&self.host)
            .filter(|_| self.port != 0)
            .ok_or("Use a DNS name or IP address and a port from 1 to 65535")?;
        let mut nick = self.nick.bytes();
        let nick_start = |b: u8| b.is_ascii_alphabetic() || NICK_SPECIAL.as_bytes().contains(&b);
        if self.nick.len() > 32
            || !nick.next().is_some_and(nick_start)
            || !nick.all(|b| nick_start(b) || b.is_ascii_digit() || b == b'-')
        {
            return Err("Use an IRC nickname of up to 32 bytes".into());
        }
        if self.channels.len() > MAX_CHANNELS {
            return Err(format!("Save at most {MAX_CHANNELS} channels per profile"));
        }
        for channel in &self.channels {
            if !(2..=64).contains(&channel.len())
                || !channel.starts_with(['#', '&'])
                || !channel.chars().all(|c| {
                    (c.is_ascii_graphic() || c.is_alphanumeric()) && !matches!(c, ',' | ':')
                })
            {
                return Err("Use # or & channel names of up to 64 bytes, without keys".into());
            }
        }
        if self.account.len() > 255
            || !self.account.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || NICK_SPECIAL.as_bytes().contains(&b)
                    || b".@+-".contains(&b)
            })
        {
            return Err("Use a SASL account name of up to 255 bytes, or leave it blank".into());
        }
        Ok(host)
    }

    pub fn address(&self) -> String {
        let host = self
            .host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'));
        endpoint(host.unwrap_or(&self.host), self.port)
    }

    pub(crate) fn normalized(mut self) -> Result<Self, String> {
        self.host = self.validated_host()?;
        // The server's CASEMAPPING is not known before connecting. Only fold ASCII letters.
        let mut seen = std::collections::HashSet::new();
        self.channels
            .retain(|name| seen.insert(name.to_ascii_lowercase()));
        Ok(self)
    }

    pub(crate) fn same_identity(&self, other: &Self) -> bool {
        self.host == other.host
            && self.port == other.port
            && self.nick.eq_ignore_ascii_case(&other.nick)
    }
}

pub(crate) fn endpoint(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

pub(crate) fn ipv6_host(host: &str) -> Option<Ipv6Addr> {
    let bare = host.strip_prefix('[').and_then(|s| s.strip_suffix(']'));
    bare.unwrap_or(host).parse().ok()
}

fn canonical_host(host: &str) -> Option<String> {
    if !(1..=253).contains(&host.len()) {
        return None;
    }
    if let Some(ip) = ipv6_host(host) {
        return Some(ip.to_string());
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Some(ip.to_string());
    }
    let dns = host.strip_suffix('.').unwrap_or(host);
    let mut labels = dns.rsplit('.');
    // Reject noncanonical numeric addresses before passing a host to the Windows resolver.
    let last = labels.next()?;
    let decimal = last.bytes().all(|b| b.is_ascii_digit());
    let hex = last
        .strip_prefix("0x")
        .or_else(|| last.strip_prefix("0X"))
        .is_some_and(|s| s.bytes().all(|b| b.is_ascii_hexdigit()));
    if decimal || hex {
        return None;
    }
    if std::iter::once(last).chain(labels).all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return Some(host.to_ascii_lowercase());
    }
    None
}

pub(crate) fn decode(value: &str) -> Result<Vec<Profile>, String> {
    let malformed = || "Saved server profiles are invalid".to_string();
    if value.len() > MAX_JSON_BYTES {
        return Err(malformed());
    }
    let stored: Vec<Profile> = serde_json::from_str(value).map_err(|_| malformed())?;
    if stored.len() > MAX_PROFILES {
        return Err(malformed());
    }
    let mut profiles: Vec<Profile> = Vec::with_capacity(stored.len());
    for profile in stored {
        let profile = profile.normalized().map_err(|_| malformed())?;
        if !profiles.iter().any(|saved| saved.same_identity(&profile)) {
            profiles.push(profile);
        }
    }
    Ok(profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Profile {
        Profile {
            host: "irc.example".into(),
            port: 6697,
            tls: true,
            nick: "Avery_1".into(),
            channels: vec!["#lounge".into()],
            account: String::new(),
        }
    }

    #[test]
    fn validates_and_formats_dns_ipv4_and_ipv6_hosts() {
        for (host, canonical, address) in [
            ("IRC.Example", "irc.example", "irc.example:6697"),
            ("192.0.2.1", "192.0.2.1", "192.0.2.1:6697"),
            ("[2001:DB8:0::1]", "2001:db8::1", "[2001:db8::1]:6697"),
            ("::1", "::1", "[::1]:6697"),
        ] {
            let profile = Profile {
                host: host.into(),
                ..sample()
            };
            profile.validate().unwrap();
            let profile = profile.normalized().unwrap();
            assert_eq!(profile.host, canonical);
            assert_eq!(profile.address(), address);
        }
        for host in [
            "",
            "irc.example:6697",
            "irc://irc.example",
            "irc.example/private",
            "user@host",
            "[192.0.2.1]",
            "[::1]:6697",
            "[::1",
            "fe80::1%2",
            "192.0.256.1",
            "127.1",
            "0x7f000001",
            "127.000.000.001",
            "bad..host",
            "-host",
            "host-",
            "é.example",
            "irc.example\r\n",
            "irc.example\0",
        ] {
            assert!(
                Profile {
                    host: host.into(),
                    ..sample()
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            Profile {
                host: "a".repeat(64),
                ..sample()
            }
            .validate()
            .is_err()
        );
        assert!(
            Profile {
                port: 0,
                ..sample()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn validates_bounded_nick_account_and_keyless_channels() {
        let profile = Profile {
            nick: "_avery-2".into(),
            channels: vec!["#日本語".into(), "&local".into(), "#日本語".into()],
            account: "Avery@example.net".into(),
            ..sample()
        };
        assert_eq!(
            profile.normalized().unwrap().channels,
            ["#日本語", "&local"]
        );
        for nick in ["", "2nick", "Avery\r\nJOIN #other", "#avery", "a/b", "é"] {
            assert!(
                Profile {
                    nick: nick.into(),
                    ..sample()
                }
                .validate()
                .is_err()
            );
        }
        for channel in [
            "0",
            "#",
            "#room key",
            "#room,key",
            "#room:key",
            "#room\tkey",
            "#a\u{202e}b",
        ] {
            assert!(
                Profile {
                    channels: vec![channel.into()],
                    ..sample()
                }
                .validate()
                .is_err()
            );
        }
        for account in ["name password", "avery\0second", "avery\t", "name:password"] {
            assert!(
                Profile {
                    account: account.into(),
                    ..sample()
                }
                .validate()
                .is_err()
            );
        }
        for profile in [
            Profile {
                nick: "a".repeat(33),
                ..sample()
            },
            Profile {
                account: "a".repeat(256),
                ..sample()
            },
            Profile {
                channels: vec![format!("#{}", "a".repeat(64))],
                ..sample()
            },
            Profile {
                channels: vec!["#room".into(); MAX_CHANNELS + 1],
                ..sample()
            },
        ] {
            assert!(profile.validate().is_err());
        }
    }

    #[test]
    fn validates_saved_settings_and_deduplicates_in_order() {
        let first = r##"{"host":"[::1]","port":6697,"tls":true,"nick":"Avery","channels":["#Dock","#DOCK"]}"##;
        let duplicate =
            r#"{"host":"0:0:0:0:0:0:0:1","port":6697,"tls":false,"nick":"avery","channels":[]}"#;
        let saved = decode(&format!("[{first},{duplicate}]")).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].host, "::1");
        assert!(saved[0].tls);
        assert_eq!(saved[0].channels, ["#Dock"]);
        assert!(saved[0].account.is_empty());
        for document in [
            "[".into(),
            "{}".into(),
            format!("[{first},null]"),
            format!("[{}]", first.replace("true", r#""true""#)),
            format!("[{}]", first.replace("6697", "65536")),
            format!(
                "[{}]",
                first.replace(r#""tls":true"#, r#""tls":true,"tls":false"#)
            ),
            format!(
                "[{}]",
                first.replace(r#""tls":true"#, r#""tls":true,"password":"unexpected""#)
            ),
            format!(
                "[{}]",
                first.replace(r#""tls":true"#, r#""tls":true,"keys":[] "#)
            ),
            serde_json::to_string(&vec![sample(); MAX_PROFILES + 1]).unwrap(),
            " ".repeat(MAX_JSON_BYTES + 1),
        ] {
            assert_eq!(
                decode(&document).err().as_deref(),
                Some("Saved server profiles are invalid")
            );
        }
    }
}
