// Adapted from KirillSachkov/herdr-kit@fceaae27b3f0d7435d512a1f23f1cd91d58eeb40
// (src/update.rs, MIT, see licenses/herdr-kit-MIT.txt).
use crate::{Build, Channel, Offer, Problem, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub channel: Channel,
    pub hours: u8,
    pub notify: bool,
    pub prefetch: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            channel: Channel::Release,
            hours: 6,
            notify: true,
            prefetch: false,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        self.channel.validate()?;
        match self.hours {
            1 | 6 | 12 | 24 => Ok(()),
            _ => Err(Problem::Interval),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Installed,
    Restored,
    Reverted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub change: Change,
    pub build: Build,
    pub at: u64,
}

/// All times are Unix seconds. Confirmations name the repository, tag and
/// content digest together. Notes, translated strings and timestamps never
/// identify a build.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub settings: Settings,
    pub installed: Option<Build>,
    pub available: Option<Offer>,
    pub checked: Option<u64>,
    pub pending: Option<Build>,
    pub cached: Option<Build>,
    pub backups: Vec<Build>,
    pub history: Vec<Entry>,
    announced: bool,
    later: Option<u64>,
    skipped: bool,
}

impl State {
    pub fn configure(&mut self, settings: Settings) -> Result<()> {
        settings.validate()?;
        if self.settings.channel != settings.channel {
            self.forget();
        }
        self.settings = settings;
        Ok(())
    }

    fn forget(&mut self) {
        self.available = None;
        self.checked = None;
        self.pending = None;
        self.cached = None;
        self.announced = false;
        self.skipped = false;
        self.later = None;
    }

    pub fn due(&self, now: u64) -> bool {
        self.settings.channel != Channel::Off
            && self.checked.is_none_or(|last| {
                now < last || now - last >= u64::from(self.settings.hours) * 3600
            })
    }

    pub fn offer(&self) -> Option<&Build> {
        self.available.as_ref().map(|offer| &offer.build)
    }

    pub fn found(&mut self, offer: Offer, now: u64) -> Result<()> {
        if !self.settings.channel.accepts(&offer.build) {
            return Err(Problem::Source);
        }
        if self.offer() != Some(&offer.build) {
            self.forget();
        }
        self.checked = Some(now);
        self.available = if self
            .installed
            .as_ref()
            .is_some_and(|current| current == &offer.build || offer.build.older_than(current))
        {
            None
        } else {
            Some(offer)
        };
        Ok(())
    }

    pub fn confirm(&self, build: &Build) -> Result<()> {
        if self.offer() != Some(build) || !self.settings.channel.accepts(build) {
            return Err(Problem::Changed);
        }
        Ok(())
    }

    pub fn visible(&self, now: u64) -> bool {
        self.available.is_some() && !self.skipped && self.later.is_none_or(|until| now >= until)
    }

    pub fn announce(&mut self, now: u64) -> Option<Build> {
        if self.settings.channel == Channel::Off
            || !self.settings.notify
            || self.announced
            || !self.visible(now)
        {
            return None;
        }
        self.announced = true;
        self.offer().cloned()
    }

    pub fn later(&mut self, build: &Build, now: u64) -> Result<()> {
        self.confirm(build)?;
        self.later = Some(now.saturating_add(24 * 3600));
        self.announced = false;
        Ok(())
    }

    pub fn skip(&mut self, build: &Build) -> Result<()> {
        self.confirm(build)?;
        self.skipped = true;
        self.pending = None;
        Ok(())
    }

    pub fn queue(&mut self, build: &Build) -> Result<()> {
        self.confirm(build)?;
        self.pending = Some(build.clone());
        self.announced = true;
        Ok(())
    }

    pub fn cancel(&mut self, build: &Build) -> Result<()> {
        if self.pending.as_ref() != Some(build) {
            return Err(Problem::Changed);
        }
        self.pending = None;
        Ok(())
    }

    pub fn record(&mut self, change: Change, build: Build, now: u64) {
        if change != Change::Reverted {
            if let Some(old) = self.installed.replace(build.clone()) {
                self.backups.insert(0, old);
            }
            self.backups.retain(|b| b.digest != build.digest);
            self.backups.truncate(3);
            self.forget();
        } else {
            self.pending = None;
        }
        self.history.insert(
            0,
            Entry {
                change,
                build,
                at: now,
            },
        );
        self.history.truncate(30);
    }
}
