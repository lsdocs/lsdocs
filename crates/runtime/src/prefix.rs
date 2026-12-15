//! Output prefixes: the folders plugins write the whole build under
//! (`output_prefix` in their capabilities), joined in config order.

use lsdocs_protocol::SiteInfo;

/// Every declared output prefix, with the index (config order) of the
/// plugin that declared it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutputPrefix {
    /// `(plugin index, segment)`, in config order.
    pub segments: Vec<(usize, String)>,
}

impl OutputPrefix {
    /// Every segment joined with `/`, outermost first; `None` without any.
    pub fn joined(&self) -> Option<String> {
        (!self.segments.is_empty()).then(|| {
            self.segments
                .iter()
                .map(|(_, s)| s.as_str())
                .collect::<Vec<_>>()
                .join("/")
        })
    }

    /// The folder (relative to the output directory) that the prefix of
    /// the plugin at `plugin` sits in: the segments of plugins before it,
    /// joined (`""` for the outermost). `None` if it declared none.
    pub fn outside_base(&self, plugin: usize) -> Option<String> {
        let at = self.segments.iter().position(|(i, _)| *i == plugin)?;
        Some(
            self.segments[..at]
                .iter()
                .map(|(_, s)| s.as_str())
                .collect::<Vec<_>>()
                .join("/"),
        )
    }

    /// Whether some plugin declared exactly `segment`.
    pub fn has_segment(&self, segment: &str) -> bool {
        self.segments.iter().any(|(_, s)| s == segment)
    }

    /// `site` as the build writes it: its `base_url` (when set) ends in
    /// the whole prefix and `/`.
    pub fn site(&self, site: &SiteInfo) -> SiteInfo {
        let base_url = match (&site.base_url, self.joined()) {
            (Some(base), Some(joined)) => Some(format!("{}/{joined}/", base.trim_end_matches('/'))),
            (base, _) => base.clone(),
        };
        SiteInfo {
            title: site.title.clone(),
            base_url,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn prefix() -> OutputPrefix {
        OutputPrefix {
            segments: vec![(0, "fr".into()), (2, "2.1".into())],
        }
    }

    #[test]
    fn prefixes_join_in_config_order() {
        let p = prefix();
        assert_eq!(p.joined().as_deref(), Some("fr/2.1"));
        assert_eq!(p.outside_base(2).as_deref(), Some("fr"));
        assert_eq!(p.outside_base(0).as_deref(), Some(""));
        assert_eq!(p.outside_base(1), None);
        assert_eq!(OutputPrefix::default().joined(), None);
    }

    #[test]
    fn adjusted_base_url() {
        let site = SiteInfo {
            title: Some("T".into()),
            base_url: Some("https://x.org/docs".into()),
        };
        let adjusted = prefix().site(&site);
        assert_eq!(
            adjusted.base_url.as_deref(),
            Some("https://x.org/docs/fr/2.1/")
        );
        assert_eq!(adjusted.title.as_deref(), Some("T"));
        let slash = SiteInfo {
            title: None,
            base_url: Some("/docs/".into()),
        };
        assert_eq!(
            prefix().site(&slash).base_url.as_deref(),
            Some("/docs/fr/2.1/")
        );
        assert_eq!(prefix().site(&SiteInfo::default()).base_url, None);
    }

    #[test]
    fn has_segment_names_a_declared_segment() {
        assert!(prefix().has_segment("2.1"));
        assert!(!prefix().has_segment("2"));
        assert!(!prefix().has_segment("fr/2.1"));
    }
}
