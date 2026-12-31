use super::*;
use crate::profiles::Profile;
use std::net::Ipv6Addr;

fn endpoint(address: &str, tls: bool) -> Result<(String, u16), String> {
    let default = if tls { 6697 } else { 6667 };
    let invalid = "Use host:port or [IPv6]:port.";
    let (host, port) = if let Some(rest) = address.strip_prefix('[') {
        let (host, suffix) = rest.split_once(']').ok_or(invalid)?;
        host.parse::<Ipv6Addr>().map_err(|_| invalid)?;
        (
            host,
            if suffix.is_empty() {
                None
            } else {
                Some(suffix.strip_prefix(':').ok_or(invalid)?)
            },
        )
    } else if address.parse::<Ipv6Addr>().is_ok() {
        (address, None)
    } else if let Some((host, port)) = address.split_once(':') {
        (host, Some(port))
    } else {
        (address, None)
    };
    if host.is_empty() || host.contains(['[', ']']) {
        return Err(invalid.into());
    }
    let port = match port {
        None => default,
        Some(p) if p.bytes().all(|b| b.is_ascii_digit()) => p.parse().map_err(|_| invalid)?,
        _ => return Err(invalid.into()),
    };
    if port == 0 {
        return Err("Use a port from 1 to 65535.".into());
    }
    Ok((host.to_owned(), port))
}

fn auto_join(input: &str) -> Result<Vec<String>, String> {
    if input.trim().is_empty() {
        return Ok(Vec::new());
    }
    input
        .split(',')
        .map(|part| {
            let name = part.trim();
            if name.is_empty() || name.contains(char::is_whitespace) {
                return Err("Separate channels with commas. Leave out channel keys.".into());
            }
            Ok(if name.starts_with(['#', '&']) {
                name.into()
            } else {
                format!("#{name}")
            })
        })
        .collect()
}

impl Iarsee {
    fn saved_login_profile(&self, cx: &Context<Self>) -> Result<Profile, String> {
        let profile = self.connection_profile(cx)?;
        let target = crate::credentials::target(&profile)?;
        if !self
            .ws
            .profiles
            .iter()
            .any(|saved| crate::credentials::target(saved).is_ok_and(|key| key == target))
        {
            return Err("Save this TLS profile before managing its login.".into());
        }
        Ok(profile)
    }

    pub(super) fn save_login(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let result = self.saved_login_profile(cx).and_then(|profile| {
            crate::credentials::save(&profile, &self.password.read(cx).value())
        });
        self.ws.alert = match result {
            Ok(()) => format!("Login saved in {}.", crate::credentials::PROVIDER),
            Err(error) => error,
        };
        cx.notify();
    }

    pub(super) fn load_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = self
            .saved_login_profile(cx)
            .and_then(|profile| crate::credentials::load(&profile));
        match result {
            Ok(password) => {
                // Discard any previous password and its undo history first.
                self.clear_password(window, cx);
                self.password
                    .update(cx, |state, cx| state.set_value(password, window, cx));
                self.ws.alert = "Saved login loaded for this session.".into();
            }
            Err(error) => {
                self.clear_password(window, cx);
                self.ws.alert = error;
            }
        }
        cx.notify();
    }

    pub(super) fn forget_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = self
            .saved_login_profile(cx)
            .and_then(|profile| crate::credentials::forget(&profile));
        self.clear_password(window, cx);
        self.ws.alert = match result {
            Ok(()) => "Saved login forgotten; session password cleared.".into(),
            Err(error) => error,
        };
        cx.notify();
    }

    pub(super) fn clear_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.password.update(cx, |state, cx| {
            // Drop the old edit history as well as the visible value.
            *state = InputState::new(window, cx)
                .masked(true)
                .placeholder("Optional · masked");
        });
    }

    pub(super) fn connection_profile(&self, cx: &Context<Self>) -> Result<Profile, String> {
        for field in [
            &self.prompt,
            &self.nick,
            &self.channels,
            &self.account,
            &self.password,
        ] {
            commands::reject_invitation(&field.read(cx).value())?;
        }
        let (host, port) = endpoint(self.prompt.read(cx).value().trim(), self.tls)?;
        let profile = Profile {
            host,
            port,
            tls: self.tls,
            nick: self.nick.read(cx).value().trim().into(),
            channels: auto_join(&self.channels.read(cx).value())?,
            account: if self.tls {
                self.account.read(cx).value().trim().into()
            } else {
                String::new()
            },
        };
        profile.validate()?;
        Ok(profile)
    }

    pub(super) fn connection_server(&self, cx: &Context<Self>) -> Result<Server, String> {
        let Profile {
            host,
            port,
            tls,
            nick,
            channels,
            account,
        } = self.connection_profile(cx)?;
        let password = self.password.read(cx).value();
        if !account.is_empty() && password.is_empty() {
            return Err(
                "Enter the SASL password or clear the account to connect without SASL.".into(),
            );
        }
        let sasl = (tls && !password.is_empty()).then(|| {
            (
                if account.is_empty() {
                    nick.clone()
                } else {
                    account
                },
                password.to_string(),
            )
        });
        Ok(Server {
            host,
            port,
            tls,
            nick,
            channels,
            sasl,
        })
    }

    pub(super) fn load_profile(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.ws.profiles.get(index).cloned() else {
            self.ws.alert = "Profile unavailable. Reopen saved profiles.".into();
            return;
        };
        self.open(Overlay::Connect, window, cx);
        self.tls = profile.tls;
        let login = !profile.account.is_empty();
        for (field, value) in [
            (&self.prompt, profile.address()),
            (&self.nick, profile.nick),
            (&self.channels, profile.channels.join(", ")),
            (&self.account, profile.account),
        ] {
            field.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        if login {
            self.password.update(cx, |s, cx| s.focus(window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{auto_join, endpoint};

    #[test]
    fn endpoints_use_tls_defaults_and_unambiguous_ipv6_ports() {
        for (address, tls, host, port) in [
            ("chat.example", true, "chat.example", 6697),
            ("chat.example", false, "chat.example", 6667),
            ("[::1]:7000", true, "::1", 7000),
            ("[::1]", false, "::1", 6667),
            ("2001:db8::6667", true, "2001:db8::6667", 6697),
        ] {
            assert_eq!(endpoint(address, tls).unwrap(), (host.into(), port));
        }
        for invalid in [
            "",
            ":6697",
            "[::1",
            "[host]:88",
            "host:",
            "host:+23",
            "host:0",
            "host:65536",
            "[::1]suffix",
        ] {
            assert!(endpoint(invalid, true).is_err());
        }
    }

    #[test]
    fn auto_join_does_not_turn_a_key_into_a_channel() {
        assert_eq!(
            auto_join("rust, #help, &local").unwrap(),
            ["#rust", "#help", "&local"]
        );
        assert!(auto_join("").unwrap().is_empty());
        for invalid in ["#room key", "#room\tkey", "#a,,#b", "room,"] {
            assert!(auto_join(invalid).is_err());
        }
    }
}
