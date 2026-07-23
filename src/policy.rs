//! Policy: the library's own vocabulary, carried as data in policy.toml at
//! the library root. The librarian executes policy; it never embodies it.
//! No policy file means no facet vocabulary (facet filters refuse politely).

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Deserialize)]
pub struct PolicyFile {
    pub policy: PolicyMeta,
    #[serde(default)]
    pub facets: BTreeMap<String, FacetRule>,
    #[serde(default)]
    pub kinds: Vec<KindRule>,
    #[serde(default)]
    pub profiles: BTreeMap<String, Profile>,
}

/// Kind classification: `[[kinds]]` array, first matching pattern wins.
#[derive(Deserialize)]
pub struct KindRule {
    pub name: String,
    #[serde(rename = "match")]
    pub patterns: Vec<String>,
}

/// Deposit profile: what a complete deposit of this shape must include.
#[derive(Deserialize, Default)]
pub struct Profile {
    #[serde(default)]
    pub description: String,
    /// Kinds that must each appear at least once in the deposit.
    #[serde(default)]
    pub require_kinds: Vec<String>,
    /// Facet keys that must be provided for the deposit.
    #[serde(default)]
    pub require_facets: Vec<String>,
}

#[derive(Deserialize)]
pub struct PolicyMeta {
    pub version: i64,
}

#[derive(Deserialize, Default)]
pub struct FacetRule {
    /// Closed value set; empty means the key is open.
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub description: String,
}

pub struct Policy {
    pub facets: BTreeMap<String, FacetRule>,
    pub kinds: Vec<KindRule>,
    pub profiles: BTreeMap<String, Profile>,
}

/// Minimal wildcard match: `*` matches any run of characters.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == name;
    }
    let mut pos = 0usize;
    let last = parts.len() - 1;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !name.starts_with(part) {
                return false;
            }
            pos = part.len();
        } else if i == last {
            let rest = &name[pos..];
            return rest.len() >= part.len() && rest.ends_with(part);
        } else {
            match name[pos..].find(part) {
                Some(j) => pos += j + part.len(),
                None => return false,
            }
        }
    }
    true
}

impl Policy {
    pub fn load(root: &Path) -> Result<Option<Policy>> {
        let path = root.join("policy.toml");
        if !path.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let file: PolicyFile =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        if file.policy.version != 1 {
            bail!(
                "unsupported policy version {} in {}",
                file.policy.version,
                path.display()
            );
        }
        Ok(Some(Policy {
            facets: file.facets,
            kinds: file.kinds,
            profiles: file.profiles,
        }))
    }

    /// Classify a filename against the `[[kinds]]` rules; first match wins.
    pub fn classify(&self, name: &str) -> Option<&str> {
        self.kinds
            .iter()
            .find(|rule| rule.patterns.iter().any(|p| glob_match(p, name)))
            .map(|rule| rule.name.as_str())
    }

    pub fn keys(&self) -> Vec<&str> {
        self.facets.keys().map(String::as_str).collect()
    }

    /// Validate that a key exists in the authority (any value).
    pub fn validate_key(&self, key: &str) -> Result<()> {
        if !self.facets.contains_key(key) {
            bail!(
                "facet key '{key}' is not in the library's authority (policy.toml defines: {})",
                self.keys().join(", ")
            );
        }
        Ok(())
    }

    /// Validate a facet assignment against the authority.
    pub fn validate(&self, key: &str, value: &str) -> Result<()> {
        let Some(rule) = self.facets.get(key) else {
            bail!(
                "facet key '{key}' is not in the library's authority (policy.toml defines: {})",
                self.keys().join(", ")
            );
        };
        if !rule.values.is_empty() && !rule.values.iter().any(|v| v == value) {
            bail!(
                "'{value}' is not a legal value for facet '{key}' (legal: {})",
                rule.values.join(", ")
            );
        }
        Ok(())
    }
}
