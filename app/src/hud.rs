//! HUD profile: screen regions and text rules, loaded from JSON so detection can
//! be tuned without recompiling. A user override in the data dir wins over the
//! embedded default.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

pub const DEFAULT_PROFILE: &str = include_str!("../assets/hud_profile.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegionDef {
    pub rect: [f32; 4],
    #[serde(default = "one")]
    pub scale: f32,
    pub every_ms: u64,
    /// Faster cadence used while a scoreboard is on screen (full region only).
    #[serde(default)]
    pub boost_ms: Option<u64>,
}
fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeaderDef {
    pub stat: String,
    pub aliases: Vec<String>,
}

fn default_private_match() -> String {
    r"\bPRIVATE ?MATCH\b".into()
}

fn default_death_card() -> [f32; 4] {
    [0.70, 0.25, 0.29, 0.12]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RulesDef {
    pub elim_popup: Vec<String>,
    #[serde(default)]
    pub elim_popup_exclude: Vec<String>,
    pub elim_popup_regions: Vec<String>,
    pub assist_popup: Vec<String>,
    pub revive_popup: Vec<String>,
    #[serde(default)]
    pub revive_popup_exclude: Vec<String>,
    pub death_screen: Vec<String>,
    pub death_screen_regions: Vec<String>,
    pub death_killer_pattern: String,
    /// Where the death screen's "ELIMINATED BY <name>" card sits (x, y, w, h,
    /// fractions of the screen). Its heading often isn't read, but the name is.
    #[serde(default = "default_death_card")]
    pub death_card_rect: [f32; 4],
    pub match_timer: String,
    pub match_timer_regions: Vec<String>,
    pub round_banner: Vec<String>,
    pub tournament_mode: Vec<String>,
    pub other_mode: Vec<String>,
    /// A private match's own screens (lobby, loading, results header).
    #[serde(default = "default_private_match")]
    pub private_match: String,
    pub match_end_victory: Vec<String>,
    pub match_end_out: Vec<String>,
    pub match_end_advance: Vec<String>,
    pub match_end_generic: Vec<String>,
    pub match_end_regions: Vec<String>,
    pub menu_keywords: Vec<String>,
    pub menu_min_hits: usize,
    pub scoreboard_headers: Vec<HeaderDef>,
    pub scoreboard_min_headers: usize,
    #[serde(default = "two")]
    pub single_letter_headers_need_full_words: usize,
    pub cash_pattern: String,
    /// Chat-box lines announcing a player leaving / joining. The name is the
    /// text before the matched phrase.
    #[serde(default)]
    pub chat_left: Vec<String>,
    #[serde(default)]
    pub chat_joined: Vec<String>,
    #[serde(default)]
    pub chat_regions: Vec<String>,
    /// Banner shown when your whole team is down ("TEAM RESPAWN IN").
    #[serde(default)]
    pub own_team_wipe: Vec<String>,
    /// Known map names, used to recognise the intro card and the post-match line.
    #[serde(default)]
    pub maps: Vec<String>,
    /// The official team names ("The Jet Setters"); scoreboard reads snap to these.
    #[serde(default)]
    pub team_names: Vec<String>,
    /// Wide headers that identify the scoreboard layout (COMBAT/SUPPORT/OBJECTIVE).
    #[serde(default)]
    pub scoreboard_anchors: Vec<String>,
    /// Fallback column x centres (fractions) used when a header isn't read.
    #[serde(default)]
    pub scoreboard_columns: BTreeMap<String, f32>,
}
fn two() -> usize {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileDef {
    pub version: u32,
    #[serde(default)]
    pub notes: String,
    pub name_similarity: f32,
    pub regions: BTreeMap<String, RegionDef>,
    pub rules: RulesDef,
}

/// Compiled, ready-to-use profile.
#[derive(Debug, Clone)]
pub struct HudProfile {
    pub def: ProfileDef,
    pub elim_popup: Vec<Regex>,
    pub elim_popup_exclude: Vec<Regex>,
    pub assist_popup: Vec<Regex>,
    pub revive_popup: Vec<Regex>,
    pub revive_popup_exclude: Vec<Regex>,
    pub death_screen: Vec<Regex>,
    pub death_killer: Regex,
    pub match_timer: Regex,
    pub round_banner: Vec<Regex>,
    pub tournament_mode: Vec<Regex>,
    pub other_mode: Vec<Regex>,
    pub private_match: Regex,
    pub end_victory: Vec<Regex>,
    pub end_out: Vec<Regex>,
    pub end_advance: Vec<Regex>,
    pub end_generic: Vec<Regex>,
    pub cash: Regex,
    pub chat_left: Vec<Regex>,
    pub chat_joined: Vec<Regex>,
    pub own_team_wipe: Vec<Regex>,
}

fn re(p: &str) -> Result<Regex> {
    RegexBuilder::new(p).case_insensitive(true).build().with_context(|| format!("bad regex {p:?}"))
}
fn res(ps: &[String]) -> Result<Vec<Regex>> {
    ps.iter().map(|p| re(p)).collect()
}

impl HudProfile {
    pub fn from_json(json: &str) -> Result<Self> {
        let def: ProfileDef = serde_json::from_str(json).context("parse HUD profile")?;
        Self::compile(def)
    }

    pub fn compile(def: ProfileDef) -> Result<Self> {
        let r = &def.rules;
        Ok(Self {
            elim_popup: res(&r.elim_popup)?,
            elim_popup_exclude: res(&r.elim_popup_exclude)?,
            assist_popup: res(&r.assist_popup)?,
            revive_popup: res(&r.revive_popup)?,
            revive_popup_exclude: res(&r.revive_popup_exclude)?,
            death_screen: res(&r.death_screen)?,
            death_killer: re(&r.death_killer_pattern)?,
            match_timer: re(&r.match_timer)?,
            round_banner: res(&r.round_banner)?,
            tournament_mode: res(&r.tournament_mode)?,
            other_mode: res(&r.other_mode)?,
            private_match: re(&r.private_match)?,
            end_victory: res(&r.match_end_victory)?,
            end_out: res(&r.match_end_out)?,
            end_advance: res(&r.match_end_advance)?,
            end_generic: res(&r.match_end_generic)?,
            cash: re(&r.cash_pattern)?,
            chat_left: res(&r.chat_left)?,
            chat_joined: res(&r.chat_joined)?,
            own_team_wipe: res(&r.own_team_wipe)?,
            def,
        })
    }

    pub fn default_profile() -> Self {
        Self::from_json(DEFAULT_PROFILE).expect("embedded HUD profile must be valid")
    }

    /// Load `<dir>/hud_profile.json` if it exists and is valid, otherwise the default.
    pub fn load_or_default(dir: &Path) -> (Self, Option<String>) {
        let p = dir.join("hud_profile.json");
        if p.exists() {
            match std::fs::read_to_string(&p).map_err(anyhow::Error::from).and_then(|s| Self::from_json(&s)) {
                Ok(prof) => return (prof, None),
                Err(e) => return (Self::default_profile(), Some(format!("hud_profile.json ignored: {e:#}"))),
            }
        }
        (Self::default_profile(), None)
    }

    pub fn region(&self, name: &str) -> Option<&RegionDef> {
        self.def.regions.get(name)
    }
}

pub fn any_match(rs: &[Regex], s: &str) -> bool {
    rs.iter().any(|r| r.is_match(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_profile_compiles() {
        let p = HudProfile::default_profile();
        assert!(p.region("full").is_some());
        assert!(p.match_timer.is_match("12:34"));
        assert!(p.match_timer.is_match(" 9:05 "));
        assert!(!p.match_timer.is_match("ROUND 1"));
        assert!(any_match(&p.elim_popup, "ELIMINATED SOMEGUY"));
        assert!(any_match(&p.elim_popup_exclude, "ELIMINATED BY SOMEGUY"));
        assert!(any_match(&p.death_screen, "ELIMINATED BY SOMEGUY"));
    }
}
