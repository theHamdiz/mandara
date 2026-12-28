//! Stable card identities across marketplace refreshes.

use std::sync::Arc;

use mandara_services::marketplace::{Listing, Results};

#[derive(Default)]
pub(super) struct Catalog {
    pub items: Arc<[Arc<Listing>]>,
    pub recent: Arc<[Arc<Listing>]>,
    pub total: u64,
}

impl Catalog {
    /// The listing of the repository `path` was installed from (`repo_by_dir`).
    pub fn installed(
        &self,
        path: &std::path::Path,
        repo_by_dir: &std::collections::HashMap<std::path::PathBuf, String>,
    ) -> Option<Arc<Listing>> {
        let repo = repo_by_dir.get(path)?;
        self.items.iter().find(|l| l.full_name == *repo).cloned()
    }
    /// Preserve existing positions and shared records; append new repositories.
    /// Missing records leave too, including newly moderated repositories.
    pub fn merge(&self, mut next: Results) -> Self {
        let mut items = Vec::with_capacity(next.items.len());
        for old in self.items.iter() {
            if let Some(i) = next.items.iter().position(|l| l.full_name == old.full_name) {
                let listing = next.items.remove(i);
                items.push(if **old == listing {
                    old.clone()
                } else {
                    Arc::new(listing)
                });
            }
        }
        items.extend(next.items.into_iter().map(Arc::new));
        let mut recent: Vec<_> = items.iter().filter(|l| !l.archived).cloned().collect();
        recent.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Self {
            items: items.into(),
            recent: recent.into(),
            total: next.total,
        }
    }

    pub fn truncated(&self) -> bool {
        (self.items.len() as u64) < self.total
    }
}

/// Only cards actually shown in the preceding shelf are excluded from picks.
pub(super) fn picks<'a>(top: &'a [Arc<Listing>], shown: &'a [Arc<Listing>]) -> impl Iterator<Item = &'a Arc<Listing>> {
    top.iter().filter(move |listing| !listing.archived && !shown.iter().any(|r| r.full_name == listing.full_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_cards_filling_the_new_shelf_do_not_hide_community_picks() {
        let catalog = Catalog::default().merge(Results { items: vec![listing("a/one", "One"), listing("a/two", "Two"), listing("a/three", "Three")], total: 3 });
        assert_eq!(picks(&catalog.items, &[]).count(), 3);
        let shown = [catalog.items[0].clone()];
        let remaining: Vec<_> = picks(&catalog.items, &shown).map(|l| l.full_name.as_str()).collect();
        assert_eq!(remaining, ["a/two", "a/three"]);
        assert_eq!(picks(&catalog.items, &catalog.items).count(), 0);
    }

    fn listing(repo: &str, name: &str) -> Listing {
        serde_json::from_value(serde_json::json!({"full_name":repo,"name":name,"html_url":"https://example.invalid","owner":{"login":"author"}})).unwrap()
    }

    #[test]
    fn refresh_keeps_card_identity_and_order_but_applies_removals_and_metadata_changes() {
        let catalog = Catalog::default().merge(Results {
            items: vec![
                listing("a/one", "One"),
                listing("a/two", "Two"),
                listing("a/blocked", "Hidden"),
            ],
            total: 3,
        });
        let next = catalog.merge(Results {
            items: vec![
                listing("a/new", "New"),
                listing("a/two", "Updated"),
                listing("a/one", "One"),
            ],
            total: 3,
        });
        assert_eq!(
            next.items
                .iter()
                .map(|l| l.full_name.as_str())
                .collect::<Vec<_>>(),
            ["a/one", "a/two", "a/new"]
        );
        assert!(Arc::ptr_eq(&catalog.items[0], &next.items[0]));
        assert!(!Arc::ptr_eq(&catalog.items[1], &next.items[1]));
        assert_eq!(next.items[1].name, "Updated");
        assert!(!next.items.iter().any(|l| l.full_name == "a/blocked"));
    }

    #[test]
    fn installation_reuses_the_listing_only_for_its_verified_origin_folder() {
        let catalog = Catalog::default().merge(Results {
            items: vec![listing("a/picker", "Picker")],
            total: 1,
        });
        let path = std::path::Path::new("/plugins/picker");
        let origins = std::collections::HashMap::from([(path.to_path_buf(), "a/picker".to_string())]);
        assert!(
            Arc::ptr_eq(
                &catalog.items[0],
                &catalog.installed(path, &origins).unwrap()
            ),
            "installation keeps the original card"
        );
        assert!(
            catalog
                .installed(std::path::Path::new("/plugins-dev/picker"), &origins)
                .is_none(),
            "a development copy with the same id is a separate plugin"
        );
        let moved = std::collections::HashMap::from([(path.to_path_buf(), "b/picker".to_string())]);
        assert!(
            catalog.installed(path, &moved).is_none(),
            "a different publisher cannot replace a listing by reusing its id"
        );
    }
}
