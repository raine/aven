use std::collections::BTreeMap;

use anyhow::Result;
use aven_core::db::Database;
use serde::Serialize;

use crate::cli::PrimeArgs;
use crate::query::{
    self, SortDirection, TaskAvailabilityFilter, TaskFilters, TaskQueryMode, TaskSort,
};
use crate::render::{print_json_pretty, quote};
use crate::workspaces::Workspace;

pub(crate) async fn run(
    database: &Database,
    workspace: &Workspace,
    args: PrimeArgs,
    routing: &crate::routing::InvocationRouting<'_>,
) -> Result<()> {
    let report = build_report(
        database,
        workspace,
        args.project.as_deref(),
        args.limit,
        routing,
    )
    .await?;
    if args.json {
        print_json_pretty(&report)?;
    } else {
        PrimeTextRenderer::print(&report);
    }
    Ok(())
}

const DEFAULT_PRIME_LIMIT: usize = 30;

#[derive(Serialize)]
struct PrimeReport {
    project: Option<String>,
    unavailable_reason: Option<String>,
    open_issue_sample: usize,
    backlog_count: usize,
    omitted_count: usize,
    conventions: PrimeConventions,
    top_blockers: Vec<PrimeBlocker>,
    active: Vec<PrimeIssue>,
    ready: Vec<PrimeIssue>,
    blocked: Vec<PrimeIssue>,
}

#[derive(Default, Serialize)]
struct PrimeConventions {
    title_style: String,
    statuses: String,
    labels: String,
}

#[derive(Serialize)]
struct PrimeBlocker {
    r#ref: String,
    blocks: i64,
}

#[derive(Serialize)]
struct PrimeIssue {
    r#ref: String,
    status: String,
    priority: String,
    labels: Vec<String>,
    title: String,
    is_epic: bool,
    epic_parent_ref: Option<String>,
    epic_child_refs: Vec<String>,
    blocked_by_refs: Vec<String>,
    blocks_refs: Vec<String>,
}

impl PrimeReport {
    fn unavailable(project: Option<String>, reason: &str) -> Self {
        Self {
            project,
            unavailable_reason: Some(reason.to_string()),
            open_issue_sample: 0,
            backlog_count: 0,
            omitted_count: 0,
            conventions: PrimeConventions::default(),
            top_blockers: Vec::new(),
            active: Vec::new(),
            ready: Vec::new(),
            blocked: Vec::new(),
        }
    }
}

async fn build_report(
    database: &Database,
    workspace: &Workspace,
    project_arg: Option<&str>,
    limit: Option<usize>,
    routing: &crate::routing::InvocationRouting<'_>,
) -> Result<PrimeReport> {
    let project = if let Some(project) = project_arg {
        Some(
            database
                .resolve_existing_project(&workspace.id, project)
                .await?
                .key,
        )
    } else {
        crate::projects::inferred_project_key_for_add_with_routing(database, workspace, routing)
            .await?
    };

    let Some(project) = project else {
        return Ok(PrimeReport::unavailable(
            None,
            "No current project could be inferred. Run with --project <project>.",
        ));
    };

    if database
        .find_project(&workspace.id, &project)
        .await?
        .is_none()
    {
        return Ok(PrimeReport::unavailable(Some(project), "No open issues."));
    }

    let items = database
        .list_task_summary_items(
            &workspace.id,
            prime_task_filters(project.clone()),
            TaskQueryMode::Flat,
            TaskSort::Updated,
            SortDirection::Desc,
            None,
        )
        .await?;

    Ok(report_from_items(
        project,
        &items,
        limit.unwrap_or(DEFAULT_PRIME_LIMIT),
    ))
}

fn report_from_items(project: String, items: &[query::TaskListItem], limit: usize) -> PrimeReport {
    let backlog_count = items
        .iter()
        .filter(|item| item.task.status.as_str() == "backlog")
        .count();

    let mut active: Vec<PrimeIssue> = items
        .iter()
        .filter(|item| item.task.status.as_str() == "active")
        .map(prime_issue)
        .collect();
    let mut ready: Vec<PrimeIssue> = items
        .iter()
        .filter(|item| {
            let status = item.task.status.as_str();
            status != "active" && status != "backlog" && item.unresolved_blocker_count == 0
        })
        .map(prime_issue)
        .collect();
    let mut blocked: Vec<PrimeIssue> = items
        .iter()
        .filter(|item| {
            let status = item.task.status.as_str();
            status != "active" && status != "backlog" && item.unresolved_blocker_count > 0
        })
        .map(prime_issue)
        .collect();

    let non_backlog_total = active.len() + ready.len() + blocked.len();
    let mut remaining = limit;
    active.truncate(remaining);
    remaining = remaining.saturating_sub(active.len());
    ready.truncate(remaining);
    remaining = remaining.saturating_sub(ready.len());
    blocked.truncate(remaining);
    let shown = active.len() + ready.len() + blocked.len();
    let omitted_count = non_backlog_total.saturating_sub(shown);

    let mut top_blockers = items
        .iter()
        .filter(|item| item.dependent_count > 0)
        .map(|item| PrimeBlocker {
            r#ref: item.display_ref.clone(),
            blocks: item.dependent_count,
        })
        .collect::<Vec<_>>();
    top_blockers.sort_by(|left, right| {
        right
            .blocks
            .cmp(&left.blocks)
            .then_with(|| left.r#ref.cmp(&right.r#ref))
    });
    top_blockers.truncate(3);

    let status_counts = count_values(items.iter().map(|item| item.task.status.as_str()));
    let label_counts = count_values(
        items
            .iter()
            .flat_map(|item| item.labels.iter().map(String::as_str)),
    );

    PrimeReport {
        project: Some(project),
        unavailable_reason: None,
        open_issue_sample: items.len(),
        backlog_count,
        omitted_count,
        conventions: PrimeConventions {
            title_style: "sentence case".to_string(),
            statuses: format_counts(&status_counts, 4),
            labels: format_counts(&label_counts, 6),
        },
        top_blockers,
        active,
        ready,
        blocked,
    }
}

fn prime_issue(item: &query::TaskListItem) -> PrimeIssue {
    PrimeIssue {
        r#ref: item.display_ref.clone(),
        status: item.task.status.to_string(),
        priority: item.task.priority.to_string(),
        labels: item.labels.clone(),
        title: item.task.title.clone(),
        is_epic: item.task.is_epic,
        epic_parent_ref: item
            .epic_parent
            .as_ref()
            .map(|parent| parent.display_ref.clone()),
        epic_child_refs: item
            .epic_children
            .iter()
            .map(|child| child.display_ref.clone())
            .collect(),
        blocked_by_refs: unresolved_refs(&item.depends_on),
        blocks_refs: unresolved_refs(&item.blocks),
    }
}

fn unresolved_refs(links: &[query::TaskDependencyLink]) -> Vec<String> {
    links
        .iter()
        .filter(|link| link.unresolved)
        .map(|link| link.display_ref.clone())
        .collect()
}

fn count_values<'a>(values: impl Iterator<Item = &'a str>) -> Vec<(String, usize)> {
    let mut counts = BTreeMap::<String, usize>::new();
    for value in values {
        *counts.entry(value.to_string()).or_default() += 1;
    }
    let mut counts = counts.into_iter().collect::<Vec<_>>();
    counts.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    counts
}

fn format_counts(counts: &[(String, usize)], limit: usize) -> String {
    counts
        .iter()
        .take(limit)
        .map(|(value, count)| format!("{value}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

struct PrimeTextRenderer;

impl PrimeTextRenderer {
    fn print(report: &PrimeReport) {
        println!("Run `aven skill` for CLI usage.");
        println!();

        if let Some(reason) = &report.unavailable_reason {
            println!("{reason}");
            return;
        }

        Self::print_conventions(report);
        Self::print_open_issues(report);
    }

    fn print_conventions(report: &PrimeReport) {
        println!("## Local Conventions");
        println!();
        println!(
            "Project: {}",
            report
                .project
                .as_deref()
                .expect("available report has project")
        );
        println!("Open issue sample: {}", report.open_issue_sample);
        println!(
            "Use {} for task titles: capitalize the first word and proper nouns, not every significant word.",
            report.conventions.title_style
        );
        if report.open_issue_sample == 0 {
            println!("No open issues are available for convention summaries.");
        } else {
            println!("Common statuses: {}.", report.conventions.statuses);
            if report.conventions.labels.is_empty() {
                println!("Common labels: none in open issue sample.");
            } else {
                println!("Common labels: {}.", report.conventions.labels);
            }
        }
        println!();
    }

    fn print_open_issues(report: &PrimeReport) {
        println!("## Open Issues");
        println!();
        if report.open_issue_sample == 0 {
            println!("No open issues.");
            return;
        }

        let mut summary = format!(
            "Summary: total={} active={} ready={} blocked={}",
            report.open_issue_sample,
            report.active.len(),
            report.ready.len(),
            report.blocked.len()
        );
        if report.backlog_count > 0 {
            summary.push_str(&format!(" backlog={}", report.backlog_count));
        }
        if report.omitted_count > 0 {
            summary.push_str(&format!(" omitted={}", report.omitted_count));
        }
        println!("{summary}");
        Self::print_top_blockers(&report.top_blockers);
        println!();
        Self::print_issue_section("Active", &report.active);
        Self::print_issue_section("Ready", &report.ready);
        Self::print_issue_section("Blocked", &report.blocked);
        if report.omitted_count > 0 {
            println!(
                "Omitted: {} more non-backlog issues (pass --limit or run `aven list --open`).",
                report.omitted_count
            );
        }
        if report.backlog_count > 0 {
            println!(
                "Backlog: {} (run `aven list --status backlog`).",
                report.backlog_count
            );
        }
    }

    fn print_top_blockers(blockers: &[PrimeBlocker]) {
        if blockers.is_empty() {
            println!("Top blockers: none.");
            return;
        }
        let summary = blockers
            .iter()
            .map(|blocker| format!("{} blocks={}", blocker.r#ref, blocker.blocks))
            .collect::<Vec<_>>();
        println!("Top blockers: {}", summary.join(", "));
    }

    fn print_issue_section(label: &str, issues: &[PrimeIssue]) {
        println!("### {label}");
        if issues.is_empty() {
            println!("(none)");
            println!();
            return;
        }
        for issue in issues {
            println!("{}", format_issue_line(issue));
        }
        println!();
    }
}

fn format_issue_line(issue: &PrimeIssue) -> String {
    let mut fields = vec![format!("{} status={}", issue.r#ref, issue.status)];
    if issue.priority != "none" {
        fields.push(format!("priority={}", issue.priority));
    }
    if !issue.labels.is_empty() {
        fields.push(format!("labels={}", issue.labels.join(",")));
    }
    if let Some(dependencies) = format_dependency_refs(&issue.blocked_by_refs) {
        fields.push(format!("blocked_by={dependencies}"));
    }
    if let Some(dependents) = format_dependency_refs(&issue.blocks_refs) {
        fields.push(format!("blocks={dependents}"));
    }
    fields.push(format!("title={}", quote(&issue.title)));
    fields.join(" ")
}

fn format_dependency_refs(refs: &[String]) -> Option<String> {
    const REF_LIMIT: usize = 3;

    if refs.is_empty() {
        return None;
    }
    let mut parts = refs.iter().take(REF_LIMIT).cloned().collect::<Vec<_>>();
    if refs.len() > REF_LIMIT {
        parts.push(format!("+{}", refs.len() - REF_LIMIT));
    }
    Some(format!("[{}]", parts.join(",")))
}

fn prime_task_filters(project: String) -> TaskFilters {
    TaskFilters {
        hide_done: true,
        exclude_epics: true,
        availability: TaskAvailabilityFilter::Available,
        ..TaskFilters::default().with_project(Some(project))
    }
}
