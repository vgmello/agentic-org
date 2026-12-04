use super::*;

#[test]
fn warm_tools_follow_the_selected_task_including_turns_without_a_worktree() {
    let office = Office::for_test(TestOffice::default());
    let team = new_uuid_v7();
    let employee = new_uuid_v7();
    let task = new_uuid_v7();
    let root = seed_worktree_record(&office, &team, &employee, &task, "T-A1", REPO_1_ID, "a1");
    let other_task = new_uuid_v7();
    seed_worktree_record(
        &office,
        &team,
        &employee,
        &other_task,
        "T-A2",
        REPO_2_ID,
        "a2",
    );
    let mut plan = SandboxPlan::host_native();
    assert!(!plan.task_binding_stale(&office, &employee, Some("T-A1")));
    plan.bind_task_worktree(Some(root.canonicalize().unwrap()));
    assert!(!plan.task_binding_stale(&office, &employee, Some(&task)));
    assert!(plan.task_binding_stale(&office, &employee, Some("T-A2")));
    assert!(plan.task_binding_stale(&office, &employee, None));
    plan.bind_task_worktree(None);
    assert!(!plan.task_binding_stale(&office, &employee, None));
    assert!(plan.task_binding_stale(&office, &employee, Some("T-A1")));
}
