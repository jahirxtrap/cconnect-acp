use crate::registry::{Entry, Launch};
use crate::ui::panel::{Panel, Row, Tab};
use crate::ui::style::Role;

pub const DISCOVER: usize = 0;
pub const INSTALLED: usize = 1;
const TITLE: &str = "Agents";
const NOUN: &str = "agents";
const DISCOVER_FOOTER: &str = "↑/↓ to navigate · ←/→ to switch · space to toggle · / to search · enter to install · esc to close";
const INSTALLED_FOOTER: &str = "←/→ to switch · u to update · a to update all · r to remove · / to search · enter to open · esc to close";

pub struct Listing {
    pub id: String,
    pub name: String,
    pub description: String,
    pub installed: Option<Launch>,
    pub entry: Option<Entry>,
}

impl Listing {
    pub fn outdated(&self) -> Option<&Entry> {
        let (entry, installed) = (self.entry.as_ref()?, self.installed.as_ref()?);
        entry.outdated(installed).then_some(entry)
    }

    fn version(&self) -> String {
        self.installed.as_ref().and_then(|launch| launch.version.clone()).unwrap_or_default()
    }

    pub fn status(&self) -> Option<(String, Role)> {
        match (self.installed.is_some(), self.outdated(), self.entry.as_ref().and_then(Entry::missing)) {
            (true, Some(entry), _) => Some((format!("update {} → {}", self.version(), entry.version), Role::Warning)),
            (true, None, _) => Some((format!("installed {}", self.version()), Role::Success)),
            (false, _, Some(missing)) => Some((missing.to_owned(), Role::Secondary)),
            (false, _, None) => None,
        }
    }
}

pub fn installed_listings(entries: &[Entry], installed: Vec<Launch>) -> Vec<Listing> {
    listings(entries, installed).into_iter().filter(|listing| listing.installed.is_some()).collect()
}

pub fn listings(entries: &[Entry], installed: Vec<Launch>) -> Vec<Listing> {
    let mut listed: Vec<Listing> = installed
        .into_iter()
        .map(|launch| {
            let entry = entries.iter().find(|entry| entry.id == launch.id).cloned();
            Listing {
                id: launch.id.clone(),
                name: entry.as_ref().map_or_else(|| launch.name.clone(), |entry| entry.name.clone()),
                description: entry.as_ref().map(|entry| entry.description.clone()).unwrap_or_default(),
                entry,
                installed: Some(launch),
            }
        })
        .collect();
    for entry in entries {
        if !listed.iter().any(|listing| listing.id == entry.id) {
            listed.push(Listing {
                id: entry.id.clone(),
                name: entry.name.clone(),
                description: entry.description.clone(),
                installed: None,
                entry: Some(entry.clone()),
            });
        }
    }
    listed
}

pub fn panel(listed: &[Listing], current: Option<&str>, tab: usize) -> Panel {
    let available: Vec<&Listing> = listed.iter().filter(|listing| listing.installed.is_none()).collect();
    let installed: Vec<&Listing> = listed.iter().filter(|listing| listing.installed.is_some()).collect();
    let updates = installed.iter().filter(|listing| listing.outdated().is_some()).count();
    let discover = Tab {
        name: "Discover",
        summary: format!("{} agents in the ACP registry · {} installed", listed.len(), installed.len()),
        placeholder: "Search agents…",
        noun: NOUN,
        groups: Vec::new(),
        rows: available
            .iter()
            .map(|listing| {
                let entry = listing.entry.as_ref();
                let meta = match entry.and_then(Entry::source) {
                    Some(source) => format!("{source} · {}", entry.map(|entry| entry.version.as_str()).unwrap_or_default()),
                    None => entry.and_then(Entry::missing).unwrap_or_default().to_owned(),
                };
                Row {
                    key: listing.id.clone(),
                    label: listing.name.clone(),
                    glyph: None,
                    kind: None,
                    meta,
                    detail: Some(listing.description.clone()),
                    group: 0,
                }
            })
            .collect(),
        checkable: true,
        footer: DISCOVER_FOOTER,
    };
    let installed_tab = Tab {
        name: "Installed",
        summary: match (installed.len(), updates) {
            (0, _) => "No agents installed yet".to_owned(),
            (count, 0) => format!("{count} installed · all up to date"),
            (count, updates) => format!("{count} installed · {updates} to update"),
        },
        placeholder: "Search installed agents…",
        noun: NOUN,
        groups: vec![
            ("Updates available".to_owned(), format!("{updates} to update · u to update")),
            ("Up to date".to_owned(), String::new()),
        ],
        rows: installed
            .iter()
            .map(|listing| {
                let in_use = current == Some(listing.id.as_str());
                let (glyph, meta, group) = match listing.outdated() {
                    Some(entry) => (("⚠", Role::Warning), format!("{} → {}", listing.version(), entry.version), 0),
                    None => (("✔", Role::Success), listing.version(), 1),
                };
                let meta = if in_use { format!("{meta} · in use") } else { meta };
                let kind = listing.entry.as_ref().and_then(Entry::source);
                Row { key: listing.id.clone(), label: listing.name.clone(), glyph: Some(glyph), kind, meta, detail: None, group }
            })
            .collect(),
        checkable: false,
        footer: INSTALLED_FOOTER,
    };
    Panel::new(TITLE, vec![discover, installed_tab], tab)
}
