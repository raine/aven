//! The changelog, fetched from GitHub at a git ref and cached on disk, for the
//! terminal app's changelog and update overlays and the desktop app's update
//! dialog.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use semver::Version;
use serde::{Deserialize, Serialize};

const CHANGELOG_URL_PREFIX: &str = "https://raw.githubusercontent.com/raine/aven";
/// The ref whose changelog lists every release, including unreleased changes.
pub(crate) const HISTORICAL_CHANGELOG_REF: &str = "main";
const CACHE_SCHEMA: u32 = 2;

/// The last fetched changelog of `main` and of one release, kept between runs.
#[derive(Deserialize, Serialize)]
pub(crate) struct ChangelogCache {
    schema: u32,
    historical: Option<String>,
    release: Option<CachedReleaseChangelog>,
}

#[derive(Deserialize, Serialize)]
struct CachedReleaseChangelog {
    git_ref: String,
    markdown: String,
}

impl ChangelogCache {
    pub(crate) fn empty() -> Self {
        Self {
            schema: CACHE_SCHEMA,
            historical: None,
            release: None,
        }
    }

    pub(crate) fn markdown(&self, git_ref: &str) -> Option<&str> {
        if git_ref == HISTORICAL_CHANGELOG_REF {
            self.historical.as_deref()
        } else {
            self.release
                .as_ref()
                .filter(|cached| cached.git_ref == git_ref)
                .map(|cached| cached.markdown.as_str())
        }
    }

    pub(crate) fn insert(&mut self, git_ref: String, markdown: String) {
        if git_ref == HISTORICAL_CHANGELOG_REF {
            self.historical = Some(markdown);
        } else {
            self.release = Some(CachedReleaseChangelog { git_ref, markdown });
        }
    }
}

fn cache_path() -> Option<PathBuf> {
    cache_base(
        std::env::var_os("XDG_CACHE_HOME").as_deref(),
        dirs::home_dir().as_deref(),
    )
    .map(|base| base.join("aven").join("changelog.json"))
}

fn cache_base(xdg_cache_home: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    xdg_cache_home
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|path| path.join(".cache")))
}

pub(crate) fn cache_enabled() -> bool {
    !cfg!(test)
}

pub(crate) fn load_cache() -> Option<ChangelogCache> {
    let contents = std::fs::read_to_string(cache_path()?).ok()?;
    let cache = serde_json::from_str::<ChangelogCache>(&contents).ok()?;
    (cache.schema == CACHE_SCHEMA).then_some(cache)
}

pub(crate) fn save_cache(cache: &ChangelogCache) {
    let Some(path) = cache_path() else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(mut file) = tempfile::NamedTempFile::new_in(parent) else {
        return;
    };
    let Ok(json) = serde_json::to_vec(cache) else {
        return;
    };
    use std::io::Write;
    if file.write_all(&json).is_ok() {
        let _ = file.persist(path);
    }
}

pub(crate) async fn fetch_changelog(git_ref: &str) -> Result<String> {
    let url = format!("{CHANGELOG_URL_PREFIX}/{git_ref}/CHANGELOG.md");
    let response = super::client()?
        .get(url)
        .send()
        .await
        .context("fetch changelog from GitHub")?
        .error_for_status()
        .context("GitHub returned an error for the changelog")?;
    let source = response.text().await.context("read GitHub changelog")?;
    parse_changelog(Some(&source))
}

/// The changelog at `git_ref`, from the cache when it holds that ref and from
/// GitHub otherwise, which then replaces the cached one.
#[cfg_attr(not(all(target_os = "macos", feature = "desktop")), allow(dead_code))]
pub(crate) async fn changelog(git_ref: &str) -> Result<String> {
    let mut cache = cache_enabled()
        .then(load_cache)
        .flatten()
        .unwrap_or_else(ChangelogCache::empty);
    if let Some(markdown) = cache.markdown(git_ref) {
        return Ok(omit_empty_unreleased_section(markdown));
    }
    let markdown = fetch_changelog(git_ref).await?;
    cache.insert(git_ref.to_string(), markdown.clone());
    if cache_enabled() {
        save_cache(&cache);
    }
    Ok(markdown)
}

pub(crate) fn parse_changelog(source: Option<&str>) -> Result<String> {
    let source = source.map(str::trim).filter(|source| !source.is_empty());
    let Some(source) = source else {
        bail!("changelog source is unavailable");
    };

    let body = if let Some(frontmatter) = source.strip_prefix("---\n") {
        let Some((_, body)) = frontmatter.split_once("\n---\n") else {
            bail!("changelog front matter is malformed");
        };
        body.trim()
    } else {
        source
    };
    let body = omit_empty_unreleased_section(body);

    if body.is_empty() || !body.lines().any(|line| line.starts_with("## ")) {
        bail!("changelog has no release sections");
    }

    Ok(body)
}

pub(crate) fn omit_empty_unreleased_section(markdown: &str) -> String {
    let lines = markdown.lines().collect::<Vec<_>>();
    let Some(start) = lines
        .iter()
        .position(|line| line.trim_end() == "## Unreleased")
    else {
        return markdown.to_string();
    };
    let end = lines[start + 1..]
        .iter()
        .position(|line| line.starts_with("## "))
        .map_or(lines.len(), |offset| start + 1 + offset);
    if lines[start + 1..end]
        .iter()
        .any(|line| !line.trim().is_empty())
    {
        return markdown.to_string();
    }

    lines[..start]
        .iter()
        .chain(&lines[end..])
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// One release's changelog entries, grouped by kind.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(all(target_os = "macos", feature = "desktop")), allow(dead_code))]
pub(crate) struct ReleaseNotes {
    pub(crate) version: Version,
    /// The release date as the changelog writes it, `YYYY-MM-DD`.
    pub(crate) date: Option<String>,
    pub(crate) intro: String,
    pub(crate) groups: Vec<NotesGroup>,
}

/// Entries of one kind, as Markdown with their kind prefix removed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(all(target_os = "macos", feature = "desktop")), allow(dead_code))]
pub(crate) struct NotesGroup {
    pub(crate) kind: NotesKind,
    /// Whether the group shows its heading. A release with only new entries
    /// doesn't.
    pub(crate) headed: bool,
    pub(crate) entries: Vec<String>,
}

/// The website's changelog groups, in the order it shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(all(target_os = "macos", feature = "desktop")), allow(dead_code))]
pub(crate) enum NotesKind {
    Breaking,
    New,
    Improved,
    Performance,
    Fixes,
}

impl NotesKind {
    const ORDER: [Self; 5] = [
        Self::Breaking,
        Self::New,
        Self::Improved,
        Self::Performance,
        Self::Fixes,
    ];

    /// The kind an entry's prefix names. Unknown prefixes, such as
    /// `Changed:`, and entries without one count as new and keep their text.
    fn of(prefix: &str) -> Option<Self> {
        match prefix {
            "Breaking" => Some(Self::Breaking),
            "New" => Some(Self::New),
            "UX" => Some(Self::Improved),
            "Perf" => Some(Self::Performance),
            "Fix" => Some(Self::Fixes),
            _ => None,
        }
    }

    #[cfg_attr(not(all(target_os = "macos", feature = "desktop")), allow(dead_code))]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Breaking => "Breaking",
            Self::New => "New",
            Self::Improved => "Improved",
            Self::Performance => "Performance",
            Self::Fixes => "Fixes",
        }
    }
}

/// The releases after `installed` up to and including `offered`, newest
/// first, with their entries grouped as the website's changelog groups them.
#[cfg_attr(not(all(target_os = "macos", feature = "desktop")), allow(dead_code))]
pub(crate) fn releases_between(
    markdown: &str,
    installed: &Version,
    offered: &Version,
) -> Vec<ReleaseNotes> {
    #[derive(Default)]
    struct Body {
        intro: Vec<String>,
        entries: Vec<String>,
    }
    let mut releases = Vec::new();
    let mut open = false;
    for line in markdown.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            open = false;
            let Some((version, date)) = release_heading(heading) else {
                continue;
            };
            if version > *installed && version <= *offered {
                releases.push((version, date, Body::default()));
                open = true;
            }
        } else if open && let Some((_, _, body)) = releases.last_mut() {
            if let Some(entry) = line.strip_prefix("- ") {
                body.entries.push(entry.trim().to_string());
            } else if body.entries.is_empty() {
                body.intro.push(line.to_owned());
            } else if line.starts_with(' ')
                && !line.trim().is_empty()
                && let Some(last) = body.entries.last_mut()
            {
                last.push(' ');
                last.push_str(line.trim());
            }
        }
    }
    releases.sort_by(|a, b| b.0.cmp(&a.0));
    releases
        .into_iter()
        .map(|(version, date, body)| ReleaseNotes {
            version,
            date,
            intro: body.intro.join("\n").trim().to_owned(),
            groups: group_entries(body.entries),
        })
        .collect()
}

/// The version and date of a `v1.2.3 (2026-11-12)` heading. Text after the
/// date, such as a badge, is ignored.
fn release_heading(heading: &str) -> Option<(Version, Option<String>)> {
    let mut words = heading.split_whitespace();
    let version = Version::parse(words.next()?.trim_start_matches('v')).ok()?;
    let date = words
        .next()
        .and_then(|word| word.strip_prefix('(')?.strip_suffix(')'))
        .map(str::to_string);
    Some((version, date))
}

fn group_entries(entries: Vec<String>) -> Vec<NotesGroup> {
    let mut groups: Vec<NotesGroup> = Vec::new();
    for kind in NotesKind::ORDER {
        let of_kind = entries
            .iter()
            .filter_map(|entry| {
                let prefixed = entry
                    .split_once(": ")
                    .filter(|(prefix, _)| prefix.chars().all(|c| c.is_alphanumeric() || c == '_'))
                    .and_then(|(prefix, rest)| Some((NotesKind::of(prefix)?, rest)));
                match prefixed {
                    Some((entry_kind, rest)) => (entry_kind == kind).then(|| rest.trim_start()),
                    None => (kind == NotesKind::New).then_some(entry.as_str()),
                }
            })
            .map(str::to_string)
            .collect::<Vec<_>>();
        if !of_kind.is_empty() {
            groups.push(NotesGroup {
                kind,
                headed: true,
                entries: of_kind,
            });
        }
    }
    if let [only] = groups.as_mut_slice()
        && only.kind == NotesKind::New
    {
        only.headed = false;
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "## Unreleased\n\n- Fix: Not out yet.\n\n\
        ## v0.1.56 (2026-11-12)\n\n\
        - New: **Aven Desktop**, your tasks in a desktop app.\n\
        - Changed: `aven daemon` picks up `config.yaml` changes.\n\
        - UX: The daily digest is per workspace.\n\
        - Perf: Search stays fast.\n\
        - Fix: Title no longer sorts Z to A.\n\
        - Breaking: `aven server` uses `server.yaml`.\n\n\
        ## v0.1.55 (2026-11-06)  `installed`\n\n\
        - Agents file requests as todo tasks.\n\n\
        ## v0.1.54 (2026-11-03)\n\n\
        - Fix: Clear the sync error.\n";

    fn v(version: &str) -> Version {
        Version::parse(version).unwrap()
    }

    #[test]
    fn repository_changelog_keeps_each_entry_on_one_source_line() {
        let wrapped_entry = include_str!("../../CHANGELOG.md")
            .lines()
            .find(|line| line.starts_with("  "));

        assert!(
            wrapped_entry.is_none(),
            "changelog entry is source-wrapped: {wrapped_entry:?}"
        );
    }

    #[test]
    fn cache_keeps_historical_and_release_content_independently() {
        let mut cache = ChangelogCache::empty();
        cache.insert(
            HISTORICAL_CHANGELOG_REF.to_string(),
            "latest history".to_string(),
        );
        cache.insert("v2.0.0".to_string(), "release notes".to_string());

        assert_eq!(
            cache.markdown(HISTORICAL_CHANGELOG_REF),
            Some("latest history")
        );
        assert_eq!(cache.markdown("v2.0.0"), Some("release notes"));

        cache.insert("v3.0.0".to_string(), "next release".to_string());

        assert_eq!(
            cache.markdown(HISTORICAL_CHANGELOG_REF),
            Some("latest history")
        );
        assert_eq!(cache.markdown("v2.0.0"), None);
        assert_eq!(cache.markdown("v3.0.0"), Some("next release"));
    }

    #[test]
    fn cached_changelog_omits_an_empty_unreleased_section() {
        let cached = "## Unreleased\n\n## v0.1.19";

        assert_eq!(omit_empty_unreleased_section(cached), "## v0.1.19");
    }

    #[test]
    fn github_changelog_omits_an_empty_unreleased_section() {
        let body = parse_changelog(Some(
            "---\ntitle: Changelog\n---\n## Unreleased\n\n## v0.1.19",
        ))
        .unwrap();

        assert_eq!(body, "## v0.1.19");
    }

    #[test]
    fn github_changelog_keeps_an_unreleased_section_with_entries() {
        let body = parse_changelog(Some(
            "## Unreleased\n\n- Fix changelog rendering.\n\n## v0.1.19",
        ))
        .unwrap();

        assert_eq!(
            body,
            "## Unreleased\n\n- Fix changelog rendering.\n\n## v0.1.19"
        );
    }

    #[test]
    fn unavailable_and_malformed_sources_are_errors() {
        for source in [
            None,
            Some(""),
            Some("---\ntitle: Changelog"),
            Some("# Notes"),
        ] {
            assert!(parse_changelog(source).is_err(), "{source:?}");
        }
    }

    #[test]
    fn intro_keeps_markdown_and_stays_with_its_release() {
        let intro = "Still here.\n\nSee [one](https://one.test) and [two](https://two.test).";
        let notes = format!(
            "## v1.2.0\n\n{intro}\n\n- Fix: A bug.\n  More detail.\n\n## v1.1.0\n- New: Search."
        );
        let releases = releases_between(&notes, &v("1.0.0"), &v("1.2.0"));
        assert_eq!(releases[0].intro, intro);
        assert_eq!(releases[0].groups[0].entries, ["A bug. More detail."]);
        assert!(releases[1].intro.is_empty());
    }

    #[test]
    fn releases_between_lists_newer_releases_newest_first() {
        let releases = releases_between(SAMPLE, &v("0.1.54"), &v("0.1.56"));

        let versions = releases
            .iter()
            .map(|release| release.version.to_string())
            .collect::<Vec<_>>();
        assert_eq!(versions, ["0.1.56", "0.1.55"]);
        assert_eq!(releases[0].date.as_deref(), Some("2026-11-12"));
        assert_eq!(
            releases[1].date.as_deref(),
            Some("2026-11-06"),
            "a badge after the date is ignored"
        );
        assert!(releases_between(SAMPLE, &v("0.1.56"), &v("0.1.56")).is_empty());
    }

    #[test]
    fn entries_group_like_the_website() {
        let releases = releases_between(SAMPLE, &v("0.1.55"), &v("0.1.56"));
        let groups = &releases[0].groups;

        let kinds = groups.iter().map(|group| group.kind).collect::<Vec<_>>();
        assert_eq!(
            kinds,
            [
                NotesKind::Breaking,
                NotesKind::New,
                NotesKind::Improved,
                NotesKind::Performance,
                NotesKind::Fixes,
            ]
        );
        assert_eq!(groups[0].entries, ["`aven server` uses `server.yaml`."]);
        assert_eq!(
            groups[1].entries,
            [
                "**Aven Desktop**, your tasks in a desktop app.",
                "Changed: `aven daemon` picks up `config.yaml` changes.",
            ],
            "known prefixes go, unknown ones stay with the new entries"
        );
        assert!(groups.iter().all(|group| group.headed));
    }

    #[test]
    fn a_release_with_only_new_entries_has_no_group_heading() {
        let releases = releases_between(SAMPLE, &v("0.1.54"), &v("0.1.55"));

        assert_eq!(releases[0].groups.len(), 1);
        assert_eq!(releases[0].groups[0].kind, NotesKind::New);
        assert!(!releases[0].groups[0].headed);
    }

    #[test]
    fn repository_changelog_groups_every_release() {
        let markdown = parse_changelog(Some(include_str!("../../CHANGELOG.md"))).unwrap();
        let releases = releases_between(&markdown, &v("0.0.0"), &v("999.0.0"));

        assert!(releases.len() > 10);
        assert!(
            releases
                .iter()
                .all(|release| !release.groups.is_empty() && release.date.is_some()),
            "every release has dated, grouped entries"
        );
    }
}
