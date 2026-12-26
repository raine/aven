use crate::ids::WorkspaceId;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::config::{AppConfig, ProjectOverrideConfig, write_config_text};

const MANAGED_MARKER: &str = "# aven-managed project path mapping";

pub fn set_scalar(path: &Path, section: &str, key: &str, value: &str) -> Result<()> {
    crate::config::check_config_write(path).with_context(|| {
        format!("Set `{section}.{key}` to {value} in your configuration source")
    })?;
    let text = if path.exists() {
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?
    } else {
        String::new()
    };
    if !text.trim().is_empty() {
        serde_saphyr::from_str::<AppConfig>(&text)
            .with_context(|| format!("could not parse {}", path.display()))?
            .validate()
            .with_context(|| format!("invalid config {}", path.display()))?;
    }
    let text = set_scalar_text(&text, section, key, value)?;
    write_edited_config(path, text)
}

/// Sets the top-level `key` to a scalar, keeping comments and every other
/// line.
pub fn set_top_level_scalar(path: &Path, key: &str, value: &str) -> Result<()> {
    crate::config::check_config_write(path)
        .with_context(|| format!("Set `{key}` to {value} in your configuration source"))?;
    let text = if path.exists() {
        fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?
    } else {
        String::new()
    };
    if !text.trim().is_empty() {
        serde_saphyr::from_str::<AppConfig>(&text)
            .with_context(|| format!("could not parse {}", path.display()))?
            .validate()
            .with_context(|| format!("invalid config {}", path.display()))?;
    }
    write_edited_config(path, set_top_level_scalar_text(&text, key, value))
}

fn set_top_level_scalar_text(text: &str, key: &str, value: &str) -> String {
    let mut lines = split_lines(text);
    if let Some(line) = find_top_level_key(&lines, key) {
        let end = find_section_end(&lines, line, 0);
        let comment = trailing_yaml_comment(&lines[line]).map(str::to_string);
        lines[line] = match comment {
            Some(comment) => format!("{key}: {value} {comment}"),
            None => format!("{key}: {value}"),
        };
        // A block value's lines go with it.
        lines.drain(line + 1..end);
    } else {
        if !lines.is_empty() && !lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("{key}: {value}"));
    }
    let mut output = lines.join("\n");
    output.push('\n');
    output
}

fn set_scalar_text(text: &str, section: &str, key: &str, value: &str) -> Result<String> {
    let mut lines = split_lines(text);
    if let Some(section_line) = find_top_level_key(&lines, section) {
        if !is_block_mapping_key(&lines[section_line], section) {
            bail!("cannot edit {section}.{key}: {section} must use a YAML block mapping");
        }
        let section_end = find_section_end(&lines, section_line, 0);
        let child_indent = mapping_child_indent(&lines, section_line + 1, section_end).unwrap_or(2);
        if let Some(key_line) =
            find_child_key(&lines, section_line + 1, section_end, child_indent, key)
        {
            let comment = trailing_yaml_comment(&lines[key_line]);
            let indentation = " ".repeat(child_indent);
            lines[key_line] = match comment {
                Some(comment) => format!("{indentation}{key}: {value} {comment}"),
                None => format!("{indentation}{key}: {value}"),
            };
        } else {
            // Comments and blank lines before the next section belong to it.
            let mut insert_at = section_end;
            while insert_at > section_line + 1
                && indent_len(&lines[insert_at - 1]) == 0
                && (lines[insert_at - 1].trim().is_empty() || lines[insert_at - 1].starts_with('#'))
            {
                insert_at -= 1;
            }
            lines.insert(
                insert_at,
                format!("{}{key}: {value}", " ".repeat(child_indent)),
            );
        }
    } else {
        if !lines.is_empty() && !lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("{section}:"));
        lines.push(format!("  {key}: {value}"));
    }
    let mut output = lines.join("\n");
    output.push('\n');
    Ok(output)
}

/// Sets each `section.key` to a YAML scalar, or removes the key when its value
/// is `None`, keeping comments and every other line.
pub fn edit_section_scalars(
    text: &str,
    section: &str,
    edits: &[(&str, Option<&str>)],
) -> Result<String> {
    let mut text = text.to_string();
    for (key, value) in edits {
        text = match value {
            Some(value) => set_scalar_text(&text, section, key, &yaml_scalar(value))?,
            None => remove_scalar_text(&text, section, key)?,
        };
    }
    Ok(text)
}

fn remove_scalar_text(text: &str, section: &str, key: &str) -> Result<String> {
    let mut lines = split_lines(text);
    let Some(section_line) = find_top_level_key(&lines, section) else {
        return Ok(text.to_string());
    };
    if !is_block_mapping_key(&lines[section_line], section) {
        bail!("cannot edit {section}.{key}: {section} must use a YAML block mapping");
    }
    let section_end = find_section_end(&lines, section_line, 0);
    let child_indent = mapping_child_indent(&lines, section_line + 1, section_end).unwrap_or(2);
    if let Some(key_line) = find_child_key(&lines, section_line + 1, section_end, child_indent, key)
    {
        lines.remove(key_line);
    }
    let mut output = lines.join("\n");
    output.push('\n');
    Ok(output)
}

fn is_block_mapping_key(line: &str, key: &str) -> bool {
    let Some(suffix) = line.trim().strip_prefix(&format!("{key}:")) else {
        return false;
    };
    let suffix = suffix.trim();
    suffix.is_empty() || suffix.starts_with('#')
}

fn mapping_child_indent(lines: &[String], start: usize, end: usize) -> Option<usize> {
    lines[start..end]
        .iter()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .map(|line| indent_len(line))
        .filter(|indent| *indent > 0)
        .min()
}

fn trailing_yaml_comment(line: &str) -> Option<&str> {
    let mut quote = None;
    let mut escaped = false;
    let bytes = line.as_bytes();
    for (index, character) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, character) {
            (Some('"'), '\\') => escaped = true,
            (Some(active), current) if active == current => quote = None,
            (None, '\'' | '"') => quote = Some(character),
            (None, '#') if index > 0 && bytes[index - 1].is_ascii_whitespace() => {
                return Some(&line[index..]);
            }
            _ => {}
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct ProjectPathMappingEdit<'a> {
    pub workspace_id: &'a WorkspaceId,
    pub workspace: &'a str,
    pub project: &'a str,
    pub path: PathBuf,
    pub move_existing: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagedProjectOverride {
    workspace_id: WorkspaceId,
    workspace: Option<String>,
    project: String,
    #[serde(default)]
    paths: Vec<PathBuf>,
}

/// The part of a config file that maps paths, without reading the rest.
#[derive(Deserialize)]
struct UnmanagedConfig {
    project: Option<UnmanagedProject>,
}

#[derive(Deserialize)]
struct UnmanagedProject {
    overrides: Option<Vec<ProjectOverrideConfig>>,
}

pub fn check_project_path_write(path: &Path, edit: &ProjectPathMappingEdit<'_>) -> Result<()> {
    crate::config::check_config_write(path).with_context(|| format!(
        "In your configuration source, merge this entry into the existing `project.overrides` sequence (replace any mapping for this path):\n- workspace_id: {}\n  project: {}\n  paths:\n    - {}",
        yaml_scalar(edit.workspace_id.as_str()), yaml_scalar(edit.project),
        yaml_scalar(&edit.path.display().to_string()),
    ))
}

pub fn add_project_path(path: &Path, edit: ProjectPathMappingEdit<'_>) -> Result<Option<String>> {
    check_project_path_write(path, &edit)?;
    let text = read_config_text(path)?;
    let text = mark_scoped_project_overrides(&text);
    let (text, mut entries) = remove_managed_entries(&text)?;
    // Entries left after removing managed blocks must never be rewritten.
    let unmanaged: Option<UnmanagedConfig> = serde_saphyr::from_str(&text)?;
    let project = unmanaged.and_then(|config| config.project);
    if let Some(overrides) = project.and_then(|project| project.overrides) {
        for entry in overrides {
            if entry.matches_workspace(Some(edit.workspace_id), Some(edit.workspace))
                && entry
                    .paths
                    .iter()
                    .any(|path| same_project_path(path, &edit.path))
            {
                bail!(
                    "path {:?} is already mapped to project {} by an unmanaged override; edit project.overrides manually (cannot use --move)",
                    edit.path,
                    entry.project_key()
                );
            }
        }
    }
    let mut previous_owners = Vec::new();
    let mut already_owned = false;
    for entry in &entries {
        if &entry.workspace_id != edit.workspace_id
            || !entry
                .paths
                .iter()
                .any(|path| same_project_path(path, &edit.path))
        {
            continue;
        }
        let owner = crate::projects::normalize_key(&entry.project);
        if owner == edit.project {
            already_owned = true;
        } else if !previous_owners.contains(&owner) {
            previous_owners.push(owner);
        }
    }
    if !previous_owners.is_empty() && !edit.move_existing {
        bail!(
            "path {:?} is already mapped to project {}; use --move to reassign it",
            edit.path,
            previous_owners.join(", ")
        );
    }
    if already_owned && previous_owners.is_empty() {
        return Ok(None);
    }
    for entry in &mut entries {
        if &entry.workspace_id == edit.workspace_id {
            entry
                .paths
                .retain(|path| !same_project_path(path, &edit.path));
        }
    }
    entries.retain(|entry| !entry.paths.is_empty());
    if let Some(entry) = entries
        .iter_mut()
        .find(|entry| &entry.workspace_id == edit.workspace_id && entry.project == edit.project)
    {
        entry.paths.push(edit.path);
    } else {
        entries.push(ManagedProjectOverride {
            workspace_id: edit.workspace_id.clone(),
            workspace: Some(edit.workspace.to_string()),
            project: edit.project.to_string(),
            paths: vec![edit.path],
        });
    }
    write_edited_config(path, append_managed_entries(&text, &entries)?)?;
    Ok((!previous_owners.is_empty()).then(|| previous_owners.join(",")))
}

fn same_project_path(left: &Path, right: &Path) -> bool {
    let resolve = |path: &Path| {
        let expanded = crate::config::expand_tilde(path).unwrap_or_else(|_| path.to_path_buf());
        fs::canonicalize(&expanded).unwrap_or(expanded)
    };
    resolve(left) == resolve(right)
}

pub fn remove_project_path(
    path: &Path,
    workspace_id: &WorkspaceId,
    project: &str,
    remove_paths: &[PathBuf],
) -> Result<bool> {
    let text = read_config_text(path)?;
    let text = mark_scoped_project_overrides(&text);
    let (text, mut entries) = remove_managed_entries(&text)?;
    let mut changed = false;
    for entry in &mut entries {
        if &entry.workspace_id == workspace_id && entry.project == project {
            let original_len = entry.paths.len();
            entry
                .paths
                .retain(|path| !remove_paths.iter().any(|remove_path| path == remove_path));
            changed |= entry.paths.len() != original_len;
        }
    }
    if changed {
        crate::config::check_config_write(path).with_context(|| format!(
            "In your configuration source, remove these paths from `project.overrides` for workspace_id {} and project {}:\n{}",
            yaml_scalar(workspace_id.as_str()), yaml_scalar(project),
            remove_paths.iter().map(|path| format!("- {}", yaml_scalar(&path.display().to_string()))).collect::<Vec<_>>().join("\n"),
        ))?;
        entries.retain(|entry| !entry.paths.is_empty());
        write_edited_config(path, append_managed_entries(&text, &entries)?)?;
    }
    Ok(changed)
}

pub fn rename_project_path(
    path: &Path,
    workspace_id: &WorkspaceId,
    old_project: &str,
    new_project: &str,
) -> Result<bool> {
    let text = read_config_text(path)?;
    let text = mark_scoped_project_overrides(&text);
    let (text, mut entries) = remove_managed_entries(&text)?;
    let mut changed = false;
    for entry in &mut entries {
        if &entry.workspace_id == workspace_id && entry.project == old_project {
            entry.project = new_project.to_string();
            changed = true;
        }
    }
    if changed {
        crate::config::check_config_write(path).with_context(|| format!(
            "In your configuration source, change `project` from {} to {} in `project.overrides` entries with workspace_id {}. Keep their paths unchanged, then retry the rename",
            yaml_scalar(old_project), yaml_scalar(new_project), yaml_scalar(workspace_id.as_str()),
        ))?;
        write_edited_config(path, append_managed_entries(&text, &entries)?)?;
    }
    Ok(changed)
}

fn read_config_text(path: &Path) -> Result<String> {
    if fs::metadata(path).is_ok_and(|metadata| !metadata.is_file()) {
        crate::config::check_config_write(path)?;
    }
    if !path.exists() {
        crate::config::check_config_write(path)?;
    }
    if path.exists() {
        return fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()));
    }
    serde_saphyr::to_string(&AppConfig::default()).context("could not serialize default config")
}

fn write_edited_config(path: &Path, text: String) -> Result<()> {
    let config = serde_saphyr::from_str::<AppConfig>(&text)
        .with_context(|| format!("edited config did not parse for {}", path.display()))?;
    config
        .validate()
        .with_context(|| format!("edited config is invalid for {}", path.display()))?;
    write_config_text(path, text)
}

fn mark_scoped_project_overrides(text: &str) -> String {
    let mut lines = split_lines(text);
    let Some(project_line) = find_top_level_key(&lines, "project") else {
        return text.to_string();
    };
    let project_end = find_section_end(&lines, project_line, 0);
    let Some(overrides_line) =
        find_child_key(&lines, project_line + 1, project_end, 2, "overrides")
    else {
        return text.to_string();
    };
    let overrides_end = find_section_end(&lines, overrides_line, 2);
    let mut changed = false;
    for index in (overrides_line + 1..overrides_end).rev() {
        if indent_len(&lines[index]) == 4
            && lines[index].trim_start().starts_with("- workspace_id:")
            && index
                .checked_sub(1)
                .is_none_or(|previous| lines[previous].trim() != MANAGED_MARKER)
        {
            lines.insert(index, format!("    {MANAGED_MARKER}"));
            changed = true;
        }
    }
    if !changed {
        return text.to_string();
    }
    let mut output = lines.join("\n");
    if text.ends_with('\n') {
        output.push('\n');
    }
    output
}

fn remove_managed_entries(text: &str) -> Result<(String, Vec<ManagedProjectOverride>)> {
    let lines = split_lines(text);
    let mut output = Vec::new();
    let mut entries = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim() != MANAGED_MARKER {
            output.push(lines[i].clone());
            i += 1;
            continue;
        }
        let marker_indent = indent_len(&lines[i]);
        let mut block = vec![lines[i].clone()];
        let mut seen_entry = false;
        i += 1;
        while i < lines.len() {
            let line = &lines[i];
            let trimmed = line.trim_start();
            let indent = indent_len(line);
            let starts_next_marker = indent == marker_indent && trimmed == MANAGED_MARKER;
            let starts_next_entry =
                seen_entry && indent == marker_indent && trimmed.starts_with("- ");
            let starts_sibling = indent < marker_indent && !trimmed.is_empty();
            if starts_next_marker || starts_sibling || starts_next_entry {
                break;
            }
            seen_entry |= indent == marker_indent && trimmed.starts_with("- ");
            block.push(line.clone());
            i += 1;
        }
        entries.push(parse_managed_entry(&block)?);
    }
    let mut text = output.join("\n");
    if text.ends_with('\n') {
        return Ok((text, entries));
    }
    if !text.is_empty() && has_trailing_newline(text.as_str(), lines.last()) {
        text.push('\n');
    }
    Ok((text, entries))
}

fn append_managed_entries(text: &str, entries: &[ManagedProjectOverride]) -> Result<String> {
    if entries.is_empty() {
        return Ok(text.to_string());
    }
    let mut lines = split_lines(text);
    let block = render_managed_entries(entries);
    if let Some(project_line) = find_top_level_key(&lines, "project") {
        let project_end = find_section_end(&lines, project_line, 0);
        if let Some(overrides_line) =
            find_child_key(&lines, project_line + 1, project_end, 2, "overrides")
        {
            if !is_block_mapping_key(&lines[overrides_line], "overrides") {
                let header: serde_json::Value =
                    serde_saphyr::from_str(lines[overrides_line].trim())?;
                if !header["overrides"].as_array().is_some_and(Vec::is_empty) {
                    bail!(
                        "cannot safely edit project path mappings: overrides must use a YAML block sequence; config unchanged"
                    );
                }
                lines[overrides_line] = format!("{}overrides:", " ".repeat(2));
            }
            let overrides_end = find_section_end(&lines, overrides_line, 2);
            insert_lines(&mut lines, overrides_end, block);
        } else {
            let insert_at = project_line + 1;
            let mut insert = vec!["  overrides:".to_string()];
            insert.extend(block);
            insert_lines(&mut lines, insert_at, insert);
        }
    } else {
        if !lines.is_empty() && !lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push("project:".to_string());
        lines.push("  overrides:".to_string());
        lines.extend(block);
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Ok(out)
}

fn parse_managed_entry(lines: &[String]) -> Result<ManagedProjectOverride> {
    let mut entries: Vec<ManagedProjectOverride> = serde_saphyr::from_str(&lines.join("\n"))
        .context(
            "cannot safely edit project path mappings: unsupported managed entry; config unchanged",
        )?;
    if entries.len() != 1 {
        bail!(
            "cannot safely edit project path mappings: expected one managed entry; config unchanged"
        );
    }
    Ok(entries.remove(0))
}

fn render_managed_entries(entries: &[ManagedProjectOverride]) -> Vec<String> {
    let mut lines = Vec::new();
    for entry in entries {
        lines.push(format!("    {MANAGED_MARKER}"));
        lines.push(format!(
            "    - workspace_id: {}",
            yaml_scalar(entry.workspace_id.as_str())
        ));
        if let Some(workspace) = &entry.workspace {
            lines.push(format!("      workspace: {}", yaml_scalar(workspace)));
        }
        lines.push(format!("      project: {}", yaml_scalar(&entry.project)));
        lines.push("      paths:".to_string());
        for path in &entry.paths {
            lines.push(format!(
                "        - {}",
                yaml_scalar(&path.display().to_string())
            ));
        }
    }
    lines
}

pub fn yaml_scalar(value: &str) -> String {
    // Scalars are spliced into fixed-indent lines, so block styles are not valid here.
    let mut options = serde_saphyr::SerializerOptions::default();
    options.prefer_block_scalars = false;
    serde_saphyr::to_string_with_options(&value, options)
        .expect("strings serialize to YAML")
        .trim_end_matches('\n')
        .to_string()
}

fn split_lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

fn insert_lines(lines: &mut Vec<String>, index: usize, new_lines: Vec<String>) {
    for (offset, line) in new_lines.into_iter().enumerate() {
        lines.insert(index + offset, line);
    }
}

fn find_top_level_key(lines: &[String], key: &str) -> Option<usize> {
    let prefix = format!("{key}:");
    lines.iter().position(|line| {
        indent_len(line) == 0
            && (line.trim() == prefix || line.trim().starts_with(&format!("{prefix} ")))
    })
}

fn find_child_key(
    lines: &[String],
    start: usize,
    end: usize,
    indent: usize,
    key: &str,
) -> Option<usize> {
    let prefix = format!("{key}:");
    (start..end).find(|index| {
        let line = &lines[*index];
        indent_len(line) == indent
            && (line.trim() == prefix || line.trim().starts_with(&format!("{prefix} ")))
    })
}

fn find_section_end(lines: &[String], start: usize, indent: usize) -> usize {
    for (index, line) in lines.iter().enumerate().skip(start + 1) {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if indent_len(line) <= indent {
            return index;
        }
    }
    lines.len()
}

fn indent_len(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn has_trailing_newline(_text: &str, last_line: Option<&String>) -> bool {
    last_line.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn protected_mappings_preserve_no_write_outcomes_and_provide_scoped_yaml() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.yaml");
        let path = dir.path().join("config.yaml");
        let workspace_id = "0000000000000000".parse().unwrap();
        let mapped = PathBuf::from("/path/quotes'\" and colon: value");
        let edit = ProjectPathMappingEdit {
            workspace_id: &workspace_id,
            workspace: "default",
            project: "app",
            path: mapped.clone(),
            move_existing: false,
        };
        add_project_path(&source, edit.clone()).unwrap();
        let original = fs::read_to_string(&source).unwrap();
        symlink(&source, &path).unwrap();
        let error = add_project_path(&path, edit).unwrap_err();
        let message = format!("{error:#}");
        let yaml = message
            .split_once("\n")
            .unwrap()
            .1
            .split(": refusing")
            .next()
            .unwrap();
        let entries: Vec<ManagedProjectOverride> = serde_saphyr::from_str(yaml).unwrap();
        assert_eq!(entries[0].workspace_id, workspace_id);
        assert_eq!(entries[0].paths, vec![mapped.clone()]);
        assert!(remove_project_path(&path, &workspace_id, "app", &[mapped]).is_err());
        assert!(rename_project_path(&path, &workspace_id, "app", "new").is_err());
        assert!(!remove_project_path(&path, &workspace_id, "absent", &[]).unwrap());
        assert!(!rename_project_path(&path, &workspace_id, "absent", "new").unwrap());
        assert_eq!(fs::read_to_string(&source).unwrap(), original);
        assert_eq!(fs::read_link(&path).unwrap(), source);
    }

    #[test]
    fn path_ownership_respects_canonical_paths_and_workspace_scope() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.yaml");
        let mapped = dir.path().join("repo");
        fs::create_dir_all(mapped.join("child")).unwrap();
        let workspace_id: WorkspaceId = "0000000000000000".parse().unwrap();
        let other_id: WorkspaceId = "0000000000000001".parse().unwrap();
        let edit = |project, move_existing| ProjectPathMappingEdit {
            workspace_id: &workspace_id,
            workspace: "default",
            project,
            path: mapped.join("child/.."),
            move_existing,
        };
        // Scoped entries starting with workspace_id are managed even without a marker.
        let original = format!(
            "project:\n  overrides:\n    - workspace_id: '{}'\n      project: first\n      paths: [{}]\n    - project: unrelated\n      workspace: elsewhere\n      paths: [{}]\n",
            workspace_id,
            yaml_scalar(mapped.to_str().unwrap()),
            yaml_scalar(mapped.to_str().unwrap())
        );
        fs::write(&config, &original).unwrap();
        assert!(
            add_project_path(&config, edit("second", false))
                .unwrap_err()
                .to_string()
                .contains("first")
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), original);
        assert_eq!(
            add_project_path(&config, edit("first", true)).unwrap(),
            None
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), original);
        assert_eq!(
            add_project_path(&config, edit("second", true))
                .unwrap()
                .as_deref(),
            Some("first")
        );
        let mut other = edit("third", false);
        other.workspace_id = &other_id;
        other.workspace = "other";
        assert_eq!(add_project_path(&config, other).unwrap(), None);
        let parsed = AppConfig::load_from_path(&config).unwrap();
        let owners: Vec<_> = parsed
            .project
            .overrides
            .iter()
            .map(|entry| (entry.project_key(), entry.workspace_id.clone()))
            .collect();
        assert_eq!(
            owners,
            vec![
                ("unrelated".into(), None),
                ("second".into(), Some(workspace_id.clone())),
                ("third".into(), Some(other_id)),
            ]
        );
    }

    #[test]
    fn unmanaged_path_conflicts_fail_closed_in_matching_workspaces() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("child")).unwrap();
        let config = dir.path().join("config.yaml");
        let workspace_id: WorkspaceId = "0000000000000000".parse().unwrap();
        for scope in [
            "",
            "      workspace: default\n",
            "      workspace_id: '0000000000000000'\n",
        ] {
            let original = format!(
                "project:\n  overrides:\n    - project: first\n{scope}      paths: [{}]\n",
                yaml_scalar(dir.path().to_str().unwrap())
            );
            fs::write(&config, &original).unwrap();
            for move_existing in [false, true] {
                let error = add_project_path(
                    &config,
                    ProjectPathMappingEdit {
                        workspace_id: &workspace_id,
                        workspace: "default",
                        project: "second",
                        path: dir.path().join("child/.."),
                        move_existing,
                    },
                )
                .unwrap_err();
                assert!(error.to_string().contains("unmanaged override"));
                assert_eq!(fs::read_to_string(&config).unwrap(), original);
            }
        }
    }

    #[test]
    fn a_path_is_added_beside_keys_that_are_not_text() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.yaml");
        let workspace_id: WorkspaceId = "0000000000000000".parse().unwrap();
        let keys = "tui:\n  keys:\n    ~: quit\n    [g, j]: help\n    1: search\n";
        for project in [
            "",
            "project:\n",
            "project:\n  overrides:\n",
            "project:\n  overrides: []\n",
            "project:\n  overrides:\n    - project: other\n      paths: [/elsewhere]\n",
        ] {
            fs::write(&config, format!("{keys}{project}")).unwrap();
            let edit = ProjectPathMappingEdit {
                workspace_id: &workspace_id,
                workspace: "default",
                project: "app",
                path: dir.path().to_path_buf(),
                move_existing: false,
            };
            add_project_path(&config, edit).unwrap();
            assert!(fs::read_to_string(&config).unwrap().starts_with(keys));
            let parsed = AppConfig::load_from_path(&config).unwrap();
            let added = parsed.project.overrides.last().unwrap();
            assert_eq!(added.project_key(), "app");
            assert_eq!(added.paths, [dir.path()]);
        }
    }

    #[test]
    fn managed_scalars_round_trip_on_single_lines() {
        let values = [
            format!("/projects/{}", "a".repeat(512)),
            "long path with spaces/".repeat(32),
            "colon: value".into(),
            "quotes'\" and \\backslash".into(),
            "#leading".into(),
            "*alias".into(),
            "!tag".into(),
            "[sequence]".into(),
            "true".into(),
            "null".into(),
            "0000000000000000".into(),
            "日本語/äö".repeat(32),
            "line\nbreak\r\ntab\tend".into(),
            " trailing spaces ...  ".into(),
            "/path/ending...".into(),
            String::new(),
        ];
        for value in values {
            let scalar = yaml_scalar(&value);
            assert!(!scalar.contains(['\n', '\r']), "{scalar:?}");
            assert_eq!(serde_saphyr::from_str::<String>(&scalar).unwrap(), value);
            let entry = ManagedProjectOverride {
                workspace_id: "0000000000000000".parse().unwrap(),
                workspace: Some(value.clone()),
                project: value.clone(),
                paths: vec![PathBuf::from(&value)],
            };
            let lines = render_managed_entries(&[entry]);
            assert!(lines.iter().all(|line| !line.contains(['\n', '\r'])));
            let parsed = parse_managed_entry(&lines).unwrap();
            assert_eq!(parsed.workspace.as_deref(), Some(value.as_str()));
            assert_eq!(parsed.project, value);
            assert_eq!(parsed.paths, [PathBuf::from(&value)]);
        }
    }

    #[test]
    fn unsupported_managed_entries_fail_closed_for_all_path_edits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        let workspace_id: WorkspaceId = "0000000000000000".parse().unwrap();
        let original = "project:\n  overrides:\n    - workspace_id: '0000000000000000'\n      project: app\n      paths: [/app]\n      extra: preserved\n";
        fs::write(&path, original).unwrap();
        for result in [
            add_project_path(
                &path,
                ProjectPathMappingEdit {
                    workspace_id: &workspace_id,
                    workspace: "default",
                    project: "other",
                    path: PathBuf::from("/other"),
                    move_existing: false,
                },
            )
            .map(|_| ()),
            remove_project_path(&path, &workspace_id, "app", &[PathBuf::from("/app")]).map(|_| ()),
            rename_project_path(&path, &workspace_id, "app", "renamed").map(|_| ()),
        ] {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("cannot safely edit")
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
    }

    #[test]
    fn scalar_edit_preserves_comments_unrelated_settings_and_indentation() {
        let text = "# config\nsync:\n    enabled: false # explanation\n    auth_token: secret\nproject:\n  overrides: []\n";

        let edited = set_scalar_text(text, "sync", "enabled", "true").unwrap();
        let edited = set_scalar_text(&edited, "sync", "server_url", "https://example.com").unwrap();

        assert!(edited.contains("# config"));
        assert!(edited.contains("    enabled: true # explanation"));
        assert!(edited.contains("    server_url: https://example.com"));
        assert!(edited.contains("    auth_token: secret"));
        assert!(edited.contains("project:\n  overrides: []"));
    }

    #[test]
    fn scalar_edit_adds_missing_sections() {
        let edited =
            set_scalar_text("sync:\n  enabled: false\n", "local", "db_path", "null").unwrap();

        assert!(edited.contains("\nlocal:\n  db_path: null\n"));
    }

    #[test]
    fn section_edits_set_and_remove_keys_before_the_next_section_comment() {
        let text = "ai:\n  provider: ollama # local\n  endpoint: http://h:1\n  timeout_seconds: 30\n\n# images\nattachments:\n  grace_days: 3\n";

        let edited = edit_section_scalars(
            text,
            "ai",
            &[
                ("provider", Some("openai")),
                ("model", Some("gpt: mini")),
                ("endpoint", None),
            ],
        )
        .unwrap();

        assert_eq!(
            edited,
            "ai:\n  provider: openai # local\n  timeout_seconds: 30\n  model: \"gpt: mini\"\n\n# images\nattachments:\n  grace_days: 3\n"
        );
    }

    #[test]
    fn top_level_scalar_edit_replaces_the_key_and_keeps_the_rest() {
        let text = "# mine\nbackground: on # chosen in the app\nsync:\n  enabled: true\n";
        assert_eq!(
            set_top_level_scalar_text(text, "background", "off"),
            "# mine\nbackground: off # chosen in the app\nsync:\n  enabled: true\n"
        );
        assert_eq!(
            set_top_level_scalar_text("sync:\n  enabled: true\n", "background", "on"),
            "sync:\n  enabled: true\n\nbackground: on\n"
        );
        assert_eq!(
            set_top_level_scalar_text("", "background", "on"),
            "background: on\n"
        );
        // A block value is replaced whole.
        assert_eq!(
            set_top_level_scalar_text(
                "background:\n  nested: 1\nscope: workspace\n",
                "background",
                "on"
            ),
            "background: on\nscope: workspace\n"
        );
    }

    #[test]
    fn background_intent_round_trips_through_the_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        set_top_level_scalar(&path, "background", "on").unwrap();
        let config = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(config.background, Some(crate::config::BackgroundIntent::On));
        set_top_level_scalar(&path, "background", "off").unwrap();
        let config = AppConfig::load_from_path(&path).unwrap();
        assert_eq!(
            config.background,
            Some(crate::config::BackgroundIntent::Off)
        );
        fs::write(&path, "sync:\n  enabled: true\n").unwrap();
        assert_eq!(AppConfig::load_from_path(&path).unwrap().background, None);
        fs::write(&path, "background: maybe\n").unwrap();
        assert!(AppConfig::load_from_path(&path).is_err());
    }

    #[test]
    fn scalar_edit_rejects_inline_mappings() {
        let error =
            set_scalar_text("sync: { enabled: false }\n", "sync", "enabled", "true").unwrap_err();

        assert!(format!("{error:#}").contains("must use a YAML block mapping"));
    }
}
