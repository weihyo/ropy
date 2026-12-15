//! Literal clipboard history search, independent of the desktop runtime.

use std::{borrow::Cow, collections::HashSet, hash::BuildHasher};

use memchr::memmem::Finder;

use crate::repository::{ClipboardRecord, ContentType, deserialize_file_paths};

/// Content type filter for the clipboard history view.
///
/// This filter controls which *content types* are shown. It is independent of
/// the favorites toggle (`favorites_only`) so users can combine them – e.g.
/// "show only favorited images".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContentFilter {
    /// Show all content types
    #[default]
    All,
    /// Show only text records
    Text,
    /// Show only image records
    Image,
    /// Show only file records
    Files,
}

/// Literal search options. Defaults to case-insensitive substring matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct SearchOptions {
    /// Preserve case instead of applying Rust Unicode lowercase to both strings.
    pub case_sensitive: bool,
    /// Require boundaries outside Unicode alphanumeric characters and underscores.
    pub whole_word: bool,
}

fn is_token_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn has_word_boundaries(content: &str, start: usize, end: usize) -> bool {
    let previous = content[..start].chars().next_back();
    let next = content[end..].chars().next();

    let has_left_boundary = previous.is_none_or(|ch| !is_token_char(ch));
    let has_right_boundary = next.is_none_or(|ch| !is_token_char(ch));

    has_left_boundary && has_right_boundary
}

fn normalized_text(text: &str, case_sensitive: bool) -> Cow<'_, str> {
    if case_sensitive {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.to_lowercase())
    }
}

// The caller normalizes the nonempty query once for the entire record set.
fn text_matches_query(content: &str, query: &Finder<'_>, options: SearchOptions) -> bool {
    let content = normalized_text(content, options.case_sensitive);
    if !options.whole_word {
        return query.find(content.as_bytes()).is_some();
    }

    let mut offset = 0;
    while let Some(relative) = query.find(&content.as_bytes()[offset..]) {
        let start = offset + relative;
        // A nonempty UTF-8 needle can only match at UTF-8 character boundaries.
        if has_word_boundaries(&content, start, start + query.needle().len()) {
            return true;
        }
        // Advance one character, not one match, so overlapping candidates survive.
        offset = content.ceil_char_boundary(start + 1);
    }
    false
}

fn file_paths_match_query(content: &str, query: &Finder<'_>, options: SearchOptions) -> bool {
    deserialize_file_paths(content)
        .iter()
        .any(|path| text_matches_query(path, query, options))
}

pub(crate) struct Matcher<'a> {
    filter: ContentFilter,
    options: SearchOptions,
    finder: Option<Finder<'a>>,
}

impl<'a> Matcher<'a> {
    pub(crate) fn new(query: &'a str, filter: ContentFilter, options: SearchOptions) -> Self {
        let finder = (!query.is_empty() && filter != ContentFilter::Image).then(|| {
            if options.case_sensitive {
                Finder::new(query.as_bytes())
            } else {
                Finder::new(query.to_lowercase().as_bytes()).into_owned()
            }
        });
        Self {
            filter,
            options,
            finder,
        }
    }

    pub(crate) const fn accepts(&self, tag: u8) -> bool {
        match self.filter {
            ContentFilter::All => self.finder.is_none() || tag != ContentType::Image.as_tag(),
            ContentFilter::Text => {
                tag == ContentType::Text.as_tag() || tag == ContentType::RichText.as_tag()
            }
            ContentFilter::Image => tag == ContentType::Image.as_tag(),
            ContentFilter::Files => tag == ContentType::FilePath.as_tag(),
        }
    }

    pub(crate) fn matches(&self, record: &ClipboardRecord) -> bool {
        if !self.accepts(record.content_type.as_tag()) {
            return false;
        }
        let Some(query) = &self.finder else {
            return true;
        };
        match record.content_type {
            ContentType::Text | ContentType::RichText => {
                text_matches_query(&record.content, query, self.options)
            }
            ContentType::FilePath => file_paths_match_query(&record.content, query, self.options),
            ContentType::Image => false,
        }
    }
}

/// Return matching source indices in input order, without sorting or mutating records.
///
/// Images match only an empty query, except that the image filter ignores the query.
/// File records search decoded, normalized paths individually.
/// Case-insensitive matching uses Unicode lowercase, not full case folding or normalization.
///
/// `filter` and `favorites_only` are independent dimensions:
/// - `filter` restricts by content type (Text / Image / Files / All).
/// - `favorites_only` further restricts to favorited records when `true`.
#[must_use]
pub fn filter_records_by_query<S: BuildHasher>(
    records: &[ClipboardRecord],
    query: &str,
    filter: ContentFilter,
    options: SearchOptions,
    favorite_ids: &HashSet<u64, S>,
    favorites_only: bool,
) -> Vec<usize> {
    let matcher = Matcher::new(query, filter, options);
    records
        .iter()
        .enumerate()
        .filter(|(_, record)| {
            (!favorites_only || favorite_ids.contains(&record.id)) && matcher.matches(record)
        })
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests;
