//! Filter an existing local snapshot. Matches convey no publisher or install trust.
use super::CatalogEntry;

const MAX_ENTRIES: usize = 128; // packages::catalog scan limit
const MAX_QUERY_CHARS: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Category {
    #[default]
    All,
    WebAssembly,
    Native,
    RequestsPermissions,
}

impl Category {
    pub(super) const OPTIONS: [(Self, &'static str); 4] = [
        (Self::All, "All"),
        (Self::WebAssembly, "WebAssembly"),
        (Self::Native, "Native"),
        (Self::RequestsPermissions, "Requests permissions"),
    ];
}

// Borrow only display metadata. The scanner bounds manifest size and validates
// permission lists; runtime and permission descriptions come from catalog_details.
struct Fields<'a> {
    text: [&'a str; 5],
    runtime: &'a str,
    permissions: &'a [String],
}

impl Fields<'_> {
    fn matches(&self, category: Category, terms: &[String]) -> bool {
        let included = match category {
            Category::All => true,
            Category::WebAssembly => self.runtime == "Sandboxed WebAssembly",
            Category::Native => self.runtime == "Native executable · may have full user access",
            Category::RequestsPermissions => !self.permissions.is_empty(),
        };
        if !included || terms.is_empty() {
            return included;
        }
        let fields: Vec<_> = self
            .text
            .into_iter()
            .chain([self.runtime])
            .chain(self.permissions.iter().map(String::as_str))
            .map(str::to_lowercase)
            .collect();
        terms
            .iter()
            .all(|term| fields.iter().any(|field| field.contains(term.as_str())))
    }
}

/// Original indices in scan order, including distinct entries with the same ID.
/// Each whitespace-separated term must occur literally in at least one field.
pub(super) fn local_indices(
    entries: &[CatalogEntry],
    query: &str,
    category: Category,
) -> Result<Vec<usize>, &'static str> {
    let fields = entries.iter().map(|entry| Fields {
        text: [
            &entry.id,
            &entry.title,
            &entry.version,
            &entry.installed,
            &entry.fingerprint,
        ],
        runtime: &entry.runtime,
        permissions: &entry.permissions,
    });
    filter(fields, query, category)
}

fn filter<'a>(
    entries: impl Iterator<Item = Fields<'a>>,
    query: &str,
    category: Category,
) -> Result<Vec<usize>, &'static str> {
    if query.chars().nth(MAX_QUERY_CHARS).is_some() {
        return Err("Use at most 128 characters for local search.");
    }
    let terms: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
    Ok(entries
        .take(MAX_ENTRIES)
        .enumerate()
        .filter_map(|(index, entry)| entry.matches(category, &terms).then_some(index))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Fields<'static> {
        Fields {
            text: ["maple", "Thé break", "Release 7", "Current", "ab:cd"],
            runtime: "Sandboxed WebAssembly",
            permissions: &[],
        }
    }

    #[test]
    fn terms_span_fields_but_never_cross_field_boundaries() {
        let search = |query| filter(std::iter::once(sample()), query, Category::All).unwrap();
        assert_eq!(search(" MaPLe\tTHÉ release 7 CURRENT ab:CD web "), [0]);
        for query in ["maple missing", ".*", "maplethé", "trusted"] {
            assert!(search(query).is_empty());
        }
    }

    #[test]
    fn categories_intersect_search_and_keep_source_indices() {
        let permissions = ["channel.commands · receive matching commands and nicknames".into()];
        let entries = || {
            [
                sample(),
                Fields {
                    runtime: "Native executable · may have full user access",
                    permissions: &permissions,
                    ..sample()
                },
                Fields {
                    runtime: "Unknown",
                    ..sample()
                },
                sample(),
            ]
            .into_iter()
        };
        let search = |query, category| filter(entries(), query, category).unwrap();
        assert_eq!(search(" \n", Category::All), [0, 1, 2, 3]);
        assert_eq!(search("maple", Category::WebAssembly), [0, 3]);
        assert_eq!(search("channel.commands", Category::Native), [1]);
        assert_eq!(search("", Category::RequestsPermissions), [1]);
        assert!(search("commands", Category::WebAssembly).is_empty());
    }

    #[test]
    fn bounds_scans_and_rejects_long_queries_without_truncating() {
        let rows = std::iter::repeat_with(sample);
        let indices = filter(rows, "", Category::All).unwrap();
        assert_eq!(indices, (0..MAX_ENTRIES).collect::<Vec<_>>());
        let mut query = "é".repeat(MAX_QUERY_CHARS);
        assert!(local_indices(&[], &query, Category::All).is_ok());
        query.push('é');
        assert!(local_indices(&[], &query, Category::All).is_err());
    }
}
