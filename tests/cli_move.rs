mod common;

use common::{TestEnv, contains_all, contains_none, extract_ref, fail, ok};

#[test]
fn move_preserves_task_identity_and_associated_data() {
    let env = TestEnv::new();
    let db = env.db("move.sqlite");
    ok(env.aven(&db, ["workspace", "create", "Source"]));
    ok(env.aven(&db, ["workspace", "create", "Target"]));
    ok(env.aven(
        &db,
        [
            "--workspace",
            "source",
            "project",
            "create",
            "Source Project",
        ],
    ));
    ok(env.aven(
        &db,
        [
            "--workspace",
            "target",
            "project",
            "create",
            "Target Project",
        ],
    ));
    ok(env.aven(
        &db,
        ["--workspace", "source", "label", "create", "important"],
    ));
    let task_ref = extract_ref(&ok(env.aven(
        &db,
        [
            "--workspace",
            "source",
            "add",
            "Move me",
            "--project",
            "Source Project",
            "--label",
            "important",
            "--metadata",
            "owner=Raine",
        ],
    )));
    ok(env.aven(
        &db,
        ["--workspace", "source", "note", &task_ref, "Keep this note"],
    ));

    let moved = ok(env.aven(
        &db,
        [
            "--workspace",
            "source",
            "move",
            &task_ref,
            "--to-workspace",
            "target",
            "--project",
            "Target Project",
        ],
    ));
    contains_all(
        &moved,
        &[
            "moved ",
            "workspace=target",
            "project=target-project",
            "moved=1 from=source to=target",
        ],
    );

    let detail = ok(env.aven(
        &db,
        [
            "--workspace",
            "target",
            "show",
            &task_ref,
            "--full",
            "--json",
        ],
    ));
    contains_all(
        &detail,
        &[
            "Move me",
            "target-project",
            "important",
            "owner",
            "Raine",
            "Keep this note",
        ],
    );
    let source = ok(env.aven(&db, ["--workspace", "source", "list", "--all"]));
    assert!(!source.contains("Move me"), "{source}");
}

#[test]
fn missing_target_project_rolls_back_without_moving_the_task() {
    let env = TestEnv::new();
    let db = env.db("move-rollback.sqlite");
    ok(env.aven(&db, ["workspace", "create", "Source"]));
    ok(env.aven(&db, ["workspace", "create", "Target"]));
    ok(env.aven(
        &db,
        [
            "--workspace",
            "source",
            "project",
            "create",
            "Source Project",
        ],
    ));
    let task_ref = extract_ref(&ok(env.aven(
        &db,
        [
            "--workspace",
            "source",
            "add",
            "Stay put",
            "--project",
            "Source Project",
        ],
    )));

    let error = fail(env.aven(
        &db,
        [
            "--workspace",
            "source",
            "move",
            &task_ref,
            "--to-workspace",
            "target",
            "--project",
            "Missing",
        ],
    ));
    contains_all(
        &error,
        &["error unknown-project input=Missing workspace=target"],
    );
    let source = ok(env.aven(&db, ["--workspace", "source", "show", &task_ref]));
    contains_all(&source, &["Stay put"]);
}

#[test]
fn unknown_ref_names_the_workspace_that_has_the_task() {
    let env = TestEnv::new();
    let db = env.db("ref-elsewhere.sqlite");
    ok(env.aven(&db, ["workspace", "create", "Source"]));
    ok(env.aven(&db, ["workspace", "create", "Target"]));
    ok(env.aven(&db, ["--workspace", "source", "project", "create", "app"]));
    let task_ref = extract_ref(&ok(env.aven(
        &db,
        [
            "--workspace",
            "source",
            "add",
            "Elsewhere",
            "--project",
            "app",
        ],
    )));
    let unknown = format!("error unknown-ref input={task_ref} workspace=target");
    let location = format!("{task_ref} is in workspace source");
    let suggestion =
        format!("aven --workspace source move {task_ref} --to-workspace target --project");

    let edit = fail(env.aven(&db, ["edit", &task_ref, "--workspace", "target"]));
    contains_all(&edit, &[&unknown, &location, &suggestion]);

    let show = fail(env.aven(&db, ["show", &task_ref, "--workspace", "target"]));
    contains_all(&show, &[&unknown, &location]);
    contains_none(&show, &["--to-workspace"]);

    let missing = fail(env.aven(&db, ["edit", "APP-ZZZZZZZZ", "--workspace", "target"]));
    contains_all(&missing, &["error unknown-ref input=APP-ZZZZZZZZ"]);
    contains_none(&missing, &["hint"]);
}
