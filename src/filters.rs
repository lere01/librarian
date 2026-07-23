//! CLI filter grammar - deliberately not a DSL. `k=v` is exact, `k~=v` is
//! substring, `sha256=<prefix>` is prefix. Item-column keys are built in;
//! any other key resolves through the library's facet authority
//! (policy.toml), querying the facets table.

use crate::policy::Policy;
use anyhow::{bail, Result};

const ITEM_KEYS: &[&str] = &["kind", "collection", "path", "source", "sha256"];

pub struct Filters {
    /// (sql fragment with ? placeholders, bound values)
    pub clauses: Vec<(String, Vec<String>)>,
}

impl Filters {
    pub fn parse(tokens: &[String], policy: Option<&Policy>) -> Result<Self> {
        let mut clauses = Vec::new();
        for t in tokens {
            let (key, value, fuzzy) = if let Some((k, v)) = t.split_once("~=") {
                (k, v, true)
            } else if let Some((k, v)) = t.split_once('=') {
                (k, v, false)
            } else {
                bail!(
                    "bad filter '{t}' (expected key=value or key~=value; item keys: {})",
                    ITEM_KEYS.join(", ")
                );
            };
            if value.is_empty() {
                bail!("empty value in filter '{t}'");
            }
            if ITEM_KEYS.contains(&key) {
                if fuzzy {
                    clauses.push((format!("{key} LIKE ?"), vec![format!("%{value}%")]));
                } else if key == "sha256" {
                    clauses.push(("sha256 LIKE ?".into(), vec![format!("{value}%")]));
                } else {
                    clauses.push((format!("{key} = ?"), vec![value.to_string()]));
                }
            } else {
                // A facet filter: only meaningful under a policy.
                let Some(policy) = policy else {
                    bail!(
                        "'{key}' is not an item key ({}) and this library has no policy.toml defining facets",
                        ITEM_KEYS.join(", ")
                    );
                };
                if fuzzy {
                    // Fuzzy facet values skip closed-set validation by design.
                    policy.validate_key(key)?;
                    clauses.push((
                        "path IN (SELECT path FROM facets WHERE key = ? AND value LIKE ?)".into(),
                        vec![key.to_string(), format!("%{value}%")],
                    ));
                } else {
                    policy.validate(key, value)?;
                    clauses.push((
                        "path IN (SELECT path FROM facets WHERE key = ? AND value = ?)".into(),
                        vec![key.to_string(), value.to_string()],
                    ));
                }
            }
        }
        Ok(Self { clauses })
    }

    pub fn where_sql(&self) -> String {
        if self.clauses.is_empty() {
            String::new()
        } else {
            format!(
                " WHERE {}",
                self.clauses
                    .iter()
                    .map(|(c, _)| c.as_str())
                    .collect::<Vec<_>>()
                    .join(" AND ")
            )
        }
    }

    pub fn params(&self) -> Vec<&str> {
        self.clauses
            .iter()
            .flat_map(|(_, vs)| vs.iter().map(String::as_str))
            .collect()
    }
}
