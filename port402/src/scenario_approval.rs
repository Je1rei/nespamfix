//! User-granted, local-only consent for an exact external startup step.
//! A settings import is never authority to run an executable or open a URL.
use super::{Channel, Start, program, site};
use crate::{assets, store};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
type Res<T> = Result<T, String>;
const CHANGED: &str = "Файл или адрес изменился. Подтвердите шаг заново в сценарии запуска.";
const STORE: &str = "Не удалось сохранить разрешения для сценария запуска.";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Approval {
    step: Start,
    digest: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Local {
    #[serde(skip)]
    channel: Channel,
    version: u8,
    entries: Vec<Approval>,
}
/// Share read access but hold off replacements until the desktop shell has
/// received the request. The handle never confers execution privileges.
pub(crate) struct Checked(Option<File>);
impl Approval {
    pub(crate) fn prepare(step: Start) -> Res<Self> {
        let digest = match &step {
            Start::Site(link) if site(link)? == *link => None,
            Start::Program(path) => Some(assets::digest(Path::new(program(path)?))?),
            _ => return Err(CHANGED.into()),
        };
        Ok(Self { step, digest })
    }
    pub(crate) fn check(&self) -> Res<Checked> {
        let file = match &self.step {
            Start::Program(path) => Some(
                File::options()
                    .read(true)
                    .share_mode(1)
                    .open(program(path)?)
                    .map_err(|_| CHANGED)?,
            ),
            Start::Site(_) => None,
            Start::Telegram|Start::Vpn|Start::Zapret => return Err(CHANGED.into()),
        };
        if &Self::prepare(self.step.clone())? != self {
            return Err(CHANGED.into());
        }
        Ok(Checked(file))
    }
}
impl Checked {
    pub(crate) fn run<T>(self, f: impl FnOnce() -> T) -> T {
        let result = f();
        drop(self.0);
        result
    }
}
fn file(channel: Channel) -> Res<PathBuf> {
    let root = store::root();
    assets::ordinary(&root, true)?;
    let slot = crate::updates::runtime::slot()?;
    Ok(root.join(if channel == Channel::Shared {
        format!("scenario-{slot}.bin")
    } else {
        format!("scenario-{slot}-{}.bin", channel.key())
    }))
}
impl Default for Local {
    fn default() -> Self {
        Self::for_channel(Channel::Shared)
    }
}
impl Local {
    pub(crate) fn for_channel(channel: Channel) -> Self {
        Self::read(channel).unwrap_or(Self {
            channel,
            version: 1,
            entries: vec![],
        })
    }
}
impl Local {
    fn read(channel: Channel) -> Res<Self> {
        if crate::updates::isolated_guest() {
            return Err(STORE.into());
        }
        let path = file(channel)?;
        assets::ordinary(&path, false)?;
        if fs::metadata(&path).map_err(|_| STORE)?.len() > 128 * 1024 {
            return Err(STORE.into());
        }
        let bytes = store::dpapi(&fs::read(path).map_err(|_| STORE)?, false)?;
        let mut value: Self = serde_json::from_slice(&bytes).map_err(|_| STORE)?;
        if value.version != 1 || value.entries.len() > super::MAX {
            return Err(STORE.into());
        }
        value.channel = channel;
        Ok(value)
    }
    fn write(&mut self, mut entries: Vec<Approval>, steps: &[Start]) -> Res<()> {
        entries.retain(|v| steps.contains(&v.step));
        if entries == self.entries {
            return Ok(());
        }
        if crate::updates::isolated_guest() {
            return Err("Проверочный профиль не открывает внешние программы.".into());
        }
        let next = Self {
            channel: self.channel,
            version: 1,
            entries,
        };
        let raw = serde_json::to_vec(&next).map_err(|_| STORE)?;
        store::save(&file(self.channel)?, &store::dpapi(&raw, true)?)?;
        *self = next;
        Ok(())
    }
    pub(crate) fn retain(&mut self, steps: &[Start]) -> Res<()> {
        self.write(self.entries.clone(), steps)
    }
    pub(crate) fn set(
        &mut self,
        step: &Start,
        proof: Option<Approval>,
        steps: &[Start],
    ) -> Res<()> {
        if !steps.contains(step)
            || matches!(step, Start::Telegram|Start::Vpn|Start::Zapret)
            || proof.as_ref().is_some_and(|p| &p.step != step)
        {
            return Err(CHANGED.into());
        }
        let mut entries = self.entries.clone();
        entries.retain(|v| &v.step != step);
        entries.extend(proof);
        self.write(entries, steps)
    }
    pub(crate) fn find(&self, step: &Start) -> Option<&Approval> {
        self.entries.iter().find(|v| &v.step == step)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_origin_and_path_are_required() {
        let step = Start::Site("https://example.org/a".into());
        let approved = Approval::prepare(step.clone()).unwrap();
        assert!(approved.check().is_ok());
        let permissions = Local {
            channel: Channel::Shared,
            version: 1,
            entries: vec![approved],
        };
        assert!(permissions.find(&step).is_some());
        for other in [
            "http://example.org/a",
            "https://example.org/b",
            "https://example.org/a?arg=1",
        ] {
            assert!(permissions.find(&Start::Site(other.into())).is_none());
        }
        assert!(Approval::prepare(Start::Site("file:///C:/bad".into())).is_err());
        assert!(Approval::prepare(Start::Telegram).is_err());
    }
    #[test]
    fn modified_program_no_longer_runs_unattended() {
        let path =
            std::env::temp_dir().join(format!("scenario-{}-payload.exe", std::process::id()));
        let mut handle = File::create_new(&path).unwrap();
        std::io::Write::write_all(&mut handle, b"inert test data").unwrap();
        drop(handle);
        let receipt = Approval::prepare(Start::Program(path.to_str().unwrap().into())).unwrap();
        assert!(receipt.check().is_ok());
        fs::write(&path, b"replacement").unwrap();
        assert!(receipt.check().is_err());
        fs::remove_file(path).unwrap();
    }
}
