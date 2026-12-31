//! One bounded snapshot per package. No guest-controlled filesystem paths.
use super::{Scope, is_link, read_bounded, unsafe_display_char};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub(super) struct Slot {
    path: PathBuf,
    identity: String,
}
const ERROR: &str = "App storage unavailable";
pub(super) fn valid(s: &str) -> bool {
    s.len() <= 1024 && !s.chars().any(unsafe_display_char)
}
impl Slot {
    pub(super) fn new(exe: &Path, scope: Option<&Scope>, digest: &str) -> Result<Self, String> {
        let id = exe
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .ok_or(ERROR)?;
        let network = scope.map_or("", |s| s.network.as_str());
        let channel = scope.map_or("", |s| s.channel.as_str());
        let identity = format!(
            "{:x}",
            Sha256::digest(format!("{id}\0{digest}\0{network}\0{channel}"))
        );
        Ok(Self {
            path: crate::platform::data_dir().join(format!("app-{:x}.state", Sha256::digest(id))),
            identity,
        })
    }
    pub(super) fn load(&self) -> Result<Option<String>, String> {
        if !self.path.try_exists().map_err(|_| ERROR)? {
            return Ok(None);
        }
        if is_link(&fs::symlink_metadata(self.path.parent().ok_or(ERROR)?).map_err(|_| ERROR)?) {
            return Err(ERROR.into());
        }
        let bytes = read_bounded(&self.path, 1089).map_err(|_| ERROR)?;
        let (identity, state) = std::str::from_utf8(&bytes)
            .map_err(|_| ERROR)?
            .split_once('\n')
            .ok_or(ERROR)?;
        Ok((identity == self.identity && valid(state)).then(|| state.to_owned()))
    }
    pub(super) fn save(&self, value: &str) -> Result<(), String> {
        let parent = self.path.parent().ok_or(ERROR)?;
        if !valid(value) || is_link(&fs::symlink_metadata(parent).map_err(|_| ERROR)?) {
            return Err(ERROR.into());
        }
        let tmp = self
            .path
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp).map_err(|_| ERROR)?;
        let result = write!(file, "{}\n{}", self.identity, value).and_then(|_| file.flush());
        drop(file);
        if result.and_then(|_| fs::rename(&tmp, &self.path)).is_err() {
            let _ = fs::remove_file(tmp);
            return Err(ERROR.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_bounded_slot_is_bound_to_image_and_channel() {
        let dir = Path::new("target").join(format!("snapshot-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let slot = |name: &str, digest: &str| {
            let scope = Scope {
                key: (0, 1),
                network: "Lab".into(),
                channel: name.into(),
            };
            let mut s =
                Slot::new(Path::new("plugins/studio/studio.wat"), Some(&scope), digest).unwrap();
            s.path = dir.join(s.path.file_name().unwrap());
            s
        };
        let a = slot("#one", "a");
        a.save(&"é".repeat(512)).unwrap();
        assert!(a.save(&"é".repeat(513)).is_err());
        assert!(a.save("bad\nstate").is_err());
        assert!(slot("#one", "b").load().unwrap().is_none());
        assert!(slot("#two", "a").load().unwrap().is_none());
        assert_eq!(a.load().unwrap().unwrap().len(), 1024);
        a.save("12").unwrap();
        assert_eq!(a.load().unwrap().as_deref(), Some("12"));
        fs::remove_file(a.path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
