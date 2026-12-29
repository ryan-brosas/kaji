use super::*;
use crate::{fix::team, session::Response};
use serde_json::json;
use std::{env, process::Command};
use tokio_util::sync::CancellationToken;

fn replies(answer: serde_json::Value) -> Vec<Response> {
    let code = r#"{ let f = kaji.file("file").await?; Ok(kaji.read_at(f,1,1).await?) }"#;
    vec![
        Response {
            text: String::new(),
            calls: vec![(
                "read".into(),
                "fabric_exec".into(),
                json!({"source":code}).to_string(),
            )],
            usage: Some((30, 20)),
            interrupted: false,
        },
        Response {
            text: answer.to_string(),
            calls: vec![],
            usage: Some((50, 20)),
            interrupted: false,
        },
    ]
}

fn recorded() -> Task {
    Task {
        goal: "Correct the label".into(),
        files: vec!["file".into()],
        editable: vec!["file".into()],
        argv: vec![
            "/usr/bin/grep".into(),
            "-qx".into(),
            "right".into(),
            "file".into(),
        ],
        models: Models::Recorded {
            lead: replies(json!({"file":"file","change":"Use right","review":"Check the label."})),
            edit: json!({"before":"wrong","after":"right"}).to_string(),
            reviewer: replies(json!({"approved":true,"reason":"Correct label."})),
        },
    }
}

fn team_send(board: &Path, actor: &str, action: serde_json::Value) -> team::Receipt {
    let state = team::show(board).unwrap();
    team::send(
        board,
        team::Request {
            id: format!("step-{}", state.revision),
            board: state.board,
            expected: state.revision,
            actor: actor.into(),
            action: serde_json::from_value(action).unwrap(),
        },
    )
    .unwrap()
}

fn fund_and_claim(board: &Path) {
    team_send(
        board,
        "lee",
        json!({"type":"limit_models","budget":{"requests":17,"cost_microusd":0}}),
    );
    team_send(board, "ada", json!({"type":"claim","task":"a"}));
}

async fn proposed_team_work() -> (tempfile::TempDir, PathBuf, PathBuf, Work) {
    let (tmp, repo) = workflow::tests::fixture();
    let board = tmp.path().join("board");
    team::create(
        &board,
        serde_json::from_value(json!({
            "id":"start","lead":"lee","peers":["ada","bob"],"attempts":2,
            "tasks":[{"id":"a","requires":[],"reviewer":"bob"}]
        }))
        .unwrap(),
    )
    .unwrap();
    fund_and_claim(&board);
    let cancelled = tmp.path().join("cancelled");
    let unused = plan_for_team_approval(
        &repo,
        &cancelled,
        recorded(),
        EditScope::Single,
        &board,
        "a",
    )
    .unwrap();
    cancel(&cancelled, &unused.authorization).unwrap();
    assert!(approval_status(&cancelled, &unused.authorization).is_err());
    let dir = tmp.path().join("work");
    let plan =
        plan_for_team_approval(&repo, &dir, recorded(), EditScope::Single, &board, "a").unwrap();
    assert!(approval_status(&dir, &plan.authorization).is_err());
    let work = run(&dir, &plan.authorization).await.unwrap();
    assert!(matches!(work.events.last(), Some(Event::Proposed { .. })));
    (tmp, dir, board, work)
}

fn journal_rows(dir: &Path, board: &Path) -> [(u128, Vec<Vec<u8>>); 3] {
    [
        Store::inspect(dir, PROFILE).unwrap(),
        Store::inspect(board, "kaji/team/1").unwrap(),
        Store::inspect(&dir.join("draft/fix"), "kaji/fix/1").unwrap(),
    ]
}

fn submit_and_approve(dir: &Path, board: &Path, work: &Work) -> u64 {
    let (_, digest) = proposal(&work.events).unwrap();
    let planned = team_send(
        board,
        "ada",
        json!({"type":"plan","task":"a","epoch":1,"text":"Check",
               "fix_dir":dir.join("draft/fix"),"digest":digest}),
    );
    let plan = planned.revision;
    team_send(
        board,
        "lee",
        json!({"type":"approve","task":"a","epoch":1,"plan":plan}),
    );
    plan
}

#[tokio::test]
async fn wake_list_requires_private_inputs_and_shares_the_supervisor_lock() {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    let (tmp, dir, board, work) = proposed_team_work().await;
    let before = journal_rows(&dir, &board);
    let path = tmp.path().join("wake.json");
    let list = json!({"board":board,"proposals":[{"dir":dir,"authorization":work.authorization}]});
    let mode =
        |file: &Path, bits| fs::set_permissions(file, fs::Permissions::from_mode(bits)).unwrap();
    fs::write(&path, list.to_string()).unwrap();
    mode(&path, 0o600);
    mode(tmp.path(), 0o755);
    assert!(WakeList::load(&path).is_err());
    mode(tmp.path(), 0o700);
    mode(&path, 0o640);
    assert!(WakeList::load(&path).is_err());
    mode(&path, 0o600);
    let link = tmp.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(WakeList::load(&link).is_err());
    fs::remove_file(&link).unwrap();
    fs::hard_link(&path, &link).unwrap();
    assert!(WakeList::load(&path).is_err());
    fs::remove_file(&link).unwrap();

    let wake = WakeList::load(&path).unwrap();
    let foreground = BoardSupervisor::open(&board, &[(&dir, &work.authorization)]).unwrap();
    assert!(wake.open().is_err());
    drop(foreground);
    assert!(wake.open().unwrap().advance().await.is_none());
    let inside = work.plan.source.join("wake.json");
    mode(&work.plan.source, 0o700);
    fs::rename(&path, &inside).unwrap();
    assert!(WakeList::load(&inside).unwrap().open().is_err());
    fs::rename(&inside, &path).unwrap();
    for count in [0, 17] {
        let mut oversized = list.clone();
        oversized["proposals"] = json!(vec![list["proposals"][0].clone(); count]);
        fs::write(&path, oversized.to_string()).unwrap();
        assert!(WakeList::load(&path).is_err());
    }
    let mut bad = list.clone();
    bad["proposals"][0]["UNGRANTED"] = json!(true);
    fs::write(&path, bad.to_string()).unwrap();
    let error = WakeList::load(&path).err().unwrap();
    assert_eq!(error.to_string(), "invalid wake list");
    fs::write(&path, format!("{list}{}", " ".repeat(64 * 1024))).unwrap();
    assert!(WakeList::load(&path).is_err());
    fs::write(&path, list.to_string()).unwrap();
    fs::rename(&path, dir.join("wake.json")).unwrap();
    assert!(WakeList::load(&dir.join("wake.json")).is_err());
    assert_eq!(journal_rows(&dir, &board), before);
}

#[tokio::test]
async fn board_schedule_checks_all_lists_before_work_and_releases_locks_on_error() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let (first_tmp, first_dir, first_board, first_work) = proposed_team_work().await;
    let (second_tmp, second_dir, second_board, second_work) = proposed_team_work().await;
    for home in [&first_tmp, &second_tmp] {
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    submit_and_approve(&first_dir, &first_board, &first_work);
    assert_eq!(
        approval_status(&first_dir, &first_work.authorization).unwrap(),
        ApprovalStatus::Ready
    );
    let write_wake = |path: &Path, board: &Path, dir: &Path, authorization: &str| {
        fs::write(
            path,
            json!({"board":board,"proposals":[{"dir":dir,"authorization":authorization}]})
                .to_string(),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        WakeList::load(path).unwrap()
    };
    let first_path = first_tmp.path().join("wake.json");
    let second_path = second_tmp.path().join("wake.json");
    let valid = [
        write_wake(
            &first_path,
            &first_board,
            &first_dir,
            &first_work.authorization,
        ),
        write_wake(
            &second_path,
            &second_board,
            &second_dir,
            &second_work.authorization,
        ),
    ];
    let before_first = journal_rows(&first_dir, &first_board);
    let before_second = journal_rows(&second_dir, &second_board);
    let first_pair = (first_dir.as_path(), first_work.authorization.as_str());
    let second_pair = (second_dir.as_path(), second_work.authorization.as_str());

    assert_eq!(
        BoardSchedule::open(&[]).err().unwrap().to_string(),
        "invalid board count"
    );
    let too_many: Vec<_> = (0..17)
        .map(|_| WakeList::load(&first_path).unwrap())
        .collect();
    assert_eq!(
        BoardSchedule::open(&too_many).err().unwrap().to_string(),
        "invalid board count"
    );

    let duplicate = [
        WakeList::load(&first_path).unwrap(),
        write_wake(
            &first_tmp.path().join("duplicate.json"),
            &first_board,
            &first_dir,
            &first_work.authorization,
        ),
    ];
    assert!(BoardSchedule::open(&duplicate).is_err());
    assert!(BoardSupervisor::open(&first_board, &[first_pair]).is_ok());

    let invalid = [
        WakeList::load(&first_path).unwrap(),
        write_wake(
            &second_tmp.path().join("invalid.json"),
            &second_board,
            &second_dir,
            "wrong authorization",
        ),
    ];
    assert!(BoardSchedule::open(&invalid).is_err());
    assert!(BoardSupervisor::open(&first_board, &[first_pair]).is_ok());

    let second_owner = BoardSupervisor::open(&second_board, &[second_pair]).unwrap();
    assert!(BoardSchedule::open(&valid).is_err());
    assert!(BoardSupervisor::open(&first_board, &[first_pair]).is_ok());
    drop(second_owner);
    let owner = BoardSchedule::open(&valid).unwrap();
    assert!(BoardSupervisor::open(&first_board, &[first_pair]).is_err());
    assert!(BoardSupervisor::open(&second_board, &[second_pair]).is_err());
    assert!(BoardSchedule::open(&valid).is_err());
    drop(owner);
    assert!(BoardSupervisor::open(&first_board, &[first_pair]).is_ok());
    assert!(BoardSupervisor::open(&second_board, &[second_pair]).is_ok());

    fs::set_permissions(&first_work.plan.source, fs::Permissions::from_mode(0o700)).unwrap();
    for parent in [&first_dir, &first_work.plan.source] {
        let foreign = write_wake(
            &parent.join("other-board.json"),
            &second_board,
            &second_dir,
            &second_work.authorization,
        );
        assert!(foreign.open().is_ok());
        let selected = [WakeList::load(&first_path).unwrap(), foreign];
        assert!(BoardSchedule::open(&selected).is_err());
        assert!(BoardSupervisor::open(&first_board, &[first_pair]).is_ok());
    }
    assert_eq!(journal_rows(&first_dir, &first_board), before_first);
    assert_eq!(journal_rows(&second_dir, &second_board), before_second);
}

#[tokio::test]
async fn board_supervision_checks_membership_and_releases_ownership_without_taking_a_writer() {
    let (_tmp, dir, board, work) = proposed_team_work().await;
    let (_other, other_dir, other_board, other_work) = proposed_team_work().await;
    let pair = (dir.as_path(), work.authorization.as_str());
    let before = journal_rows(&dir, &board);
    let unrelated = journal_rows(&other_dir, &other_board);
    assert!(BoardSupervisor::open(&board, &[]).is_err());
    assert!(BoardSupervisor::open(&board, &[pair, pair]).is_err());
    assert!(BoardSupervisor::open(&board, &[(&dir, "wrong")]).is_err());
    assert!(BoardSupervisor::open(&other_board, &[pair]).is_err());
    let mut owner = BoardSupervisor::open(&board, &[pair]).unwrap();
    assert!(BoardSupervisor::open(&board, &[pair]).is_err());
    let other =
        BoardSupervisor::open(&other_board, &[(&other_dir, &other_work.authorization)]).unwrap();
    assert!(owner.advance().await.is_none());
    assert!(!owner.is_empty());
    drop(owner);
    let mut resumed = BoardSupervisor::open(&board, &[pair]).unwrap();
    assert_eq!(journal_rows(&dir, &board), before);
    team_send(
        &board,
        "ada",
        json!({"type":"release","task":"a","epoch":1}),
    );
    let released = journal_rows(&dir, &board);
    let (index, result) = resumed.advance().await.unwrap();
    assert_eq!(index, 0);
    assert!(result.is_err());
    assert!(resumed.is_empty());
    assert_eq!(journal_rows(&dir, &board), released);
    assert!(!other.is_empty());
    assert_eq!(journal_rows(&other_dir, &other_board), unrelated);
}

#[tokio::test]
async fn approval_status_observes_the_original_window_and_exact_active_approval() {
    let (_tmp, dir, board, work) = proposed_team_work().await;
    let auth = &work.authorization;
    let expires = work.plan.expires;
    let before = journal_rows(&dir, &board);
    for _ in 0..2 {
        assert_eq!(
            approval_status(&dir, auth).unwrap(),
            ApprovalStatus::Waiting { expires }
        );
    }
    assert_eq!(
        approval_status_at(&dir, auth, expires - 1).unwrap(),
        ApprovalStatus::Waiting { expires }
    );
    assert!(approval_status_at(&dir, auth, expires).is_err());
    assert!(approval_status_at(&dir, auth, expires + 1).is_err());
    assert!(approval_status(&dir, "wrong authorization").is_err());
    assert_eq!(journal_rows(&dir, &board), before);

    let (_, digest) = proposal(&work.events).unwrap();
    let submitted = team_send(
        &board,
        "ada",
        json!({"type":"plan","task":"a","epoch":1,"text":"Check",
               "fix_dir":dir.join("draft/fix"),"digest":digest}),
    );
    let approved = submitted.revision;
    let before = journal_rows(&dir, &board);
    assert_eq!(
        approval_status(&dir, auth).unwrap(),
        ApprovalStatus::Waiting { expires }
    );
    assert_eq!(journal_rows(&dir, &board), before);
    team_send(
        &board,
        "lee",
        json!({"type":"approve","task":"a","epoch":1,"plan":approved}),
    );
    let before = journal_rows(&dir, &board);
    assert_eq!(approval_status(&dir, auth).unwrap(), ApprovalStatus::Ready);
    assert_eq!(approval_status(&dir, auth).unwrap(), ApprovalStatus::Ready);
    assert_eq!(journal_rows(&dir, &board), before);

    let (mut writer, _) = Writer::open(&dir).unwrap();
    writer
        .append(Event::TeamApproved { plan: approved })
        .unwrap();
    drop(writer);
    assert_eq!(approval_status(&dir, auth).unwrap(), ApprovalStatus::Ready);
    team_send(
        &board,
        "bob",
        json!({"type":"reject","task":"a","epoch":1,"plan":approved,"reason":"revise"}),
    );
    assert!(approval_status(&dir, auth).is_err());
    submit_and_approve(&dir, &board, &work);
    assert!(approval_status(&dir, auth).is_err());
    team_send(
        &board,
        "lee",
        json!({"type":"release","task":"a","epoch":1}),
    );
    team_send(&board, "ada", json!({"type":"claim","task":"a"}));
    assert!(approval_status(&dir, auth).is_err());
}

#[tokio::test]
async fn approval_status_refuses_a_discarded_fix_after_approval_is_pinned() {
    let (_tmp, dir, board, work) = proposed_team_work().await;
    let approved = submit_and_approve(&dir, &board, &work);
    let (mut writer, _) = Writer::open(&dir).unwrap();
    writer
        .append(Event::TeamApproved { plan: approved })
        .unwrap();
    drop(writer);
    let fix = dir.join("draft/fix");
    let review = Review::show(&fix).unwrap();
    workflow::decide(&fix, &review.digest, Decision::Discard).unwrap();
    let before = journal_rows(&dir, &board);
    assert!(approval_status(&dir, &work.authorization).is_err());
    assert_eq!(journal_rows(&dir, &board), before);
}

#[tokio::test]
async fn approval_status_refuses_non_gated_and_non_recorded_plans() {
    let (tmp, _dir, _board, work) = proposed_team_work().await;
    for (name, models, team) in [
        ("no-team", None, Some(serde_json::Value::Null)),
        ("no-gate", None, Some(json!(false))),
        (
            "live",
            Some(json!({"route":"zro","options":{
                "revision":"deepseek-v4.1-flash-1214", "account":"test",
                "max_cost_microusd":70,"request_bound_microusd":10,
                "approved_non_thinking_tools":true,"guest":false
            }})),
            None,
        ),
    ] {
        let dir = tmp.path().join(name);
        let mut store = Store::acquire(&dir, PROFILE, Some(Target::New)).unwrap();
        let mut plan = serde_json::to_value(&work.plan).unwrap();
        plan["session"] = json!(store.incarnation().to_string());
        if let Some(models) = models {
            plan["task"]["models"] = models;
        }
        if let Some(team) = team {
            if team.is_null() {
                plan["team"] = team;
            } else {
                plan["team"]["await_approval"] = team;
            }
        }
        store
            .append(0, &serde_json::to_vec(&plan).unwrap())
            .unwrap();
        drop(store);
        let auth = show(&dir).unwrap().authorization;
        assert_eq!(
            approval_status(&dir, &auth).unwrap_err().to_string(),
            "expected recorded work with team approval"
        );
    }
}

#[test]
fn creation_requires_one_absent_reviewable_path_and_existing_inputs() {
    let (tmp, repo) = workflow::tests::fixture();
    let dir = tmp.path().join("work");
    for targets in [
        &["file"][..],
        &["one", "two"],
        &[".hidden"],
        &["missing/child"],
    ] {
        let mut task = recorded();
        task.editable = targets.iter().map(|s| s.to_string()).collect();
        assert!(plan_create(&repo, &dir, task).is_err());
        assert!(!dir.exists());
    }
    let new_task = || Task {
        editable: vec!["label".into()],
        ..recorded()
    };
    let mut task = new_task();
    task.files.clear();
    assert!(plan_create(&repo, &dir, task).is_err());
    assert!(plan(&repo, &dir, new_task()).is_err());
    assert!(!dir.exists());
    let work = plan_create(&repo, &dir, new_task()).unwrap();
    assert_eq!(work.plan.edit_mode, EditScope::Create);
    assert_eq!(work.plan.revisions.len(), 1);
    assert_eq!(work.plan.revisions[0].0, "file");
}

#[test]
fn live_plan_must_fund_both_investigations_and_the_edit() {
    for (guest, minimum) in [(true, 5), (false, 7)] {
        for slots in 1..=8 {
            let models: Models = serde_json::from_value(json!({"route":"zro","options":{
                "revision":"deepseek-v4.1-flash-1214", "account":"test",
                "max_cost_microusd":slots*10,"request_bound_microusd":10,
                "approved_non_thinking_tools":true,"guest":guest
            }}))
            .unwrap();
            assert_eq!(models.binding().is_ok(), slots >= minimum);
        }
    }
}

#[tokio::test]
async fn reviewer_receives_the_goal_and_changed_range_without_lead_guidance() {
    check_reviewer_prompt(false).await;
    check_reviewer_prompt(true).await;
}

async fn check_reviewer_prompt(legacy: bool) {
    use crate::session::{OpenOptions, Session};
    let (tmp, repo) = workflow::tests::fixture();
    let dir = tmp.path().join("work");
    let mut task = recorded();
    let Models::Recorded { lead, .. } = &mut task.models else {
        unreachable!()
    };
    let rationale = "PRIVATE_LEAD_RATIONALE";
    let question = "PRIVATE_LEAD_QUESTION";
    lead[1].text = json!({"file":"file","change":rationale,"review":question}).to_string();
    let work = plan(&repo, &dir, task).unwrap();
    assert!(work.plan.neutral_review);
    let (work, dir) = if legacy {
        // Simulate a separate journal created before the prompt change.
        let dir = tmp.path().join("legacy");
        let mut store = Store::acquire(&dir, PROFILE, Some(Target::New)).unwrap();
        let mut old = serde_json::to_value(&work.plan).unwrap();
        old.as_object_mut().unwrap().remove("neutral_review");
        old["session"] = json!(store.incarnation().to_string());
        store.append(0, &serde_json::to_vec(&old).unwrap()).unwrap();
        drop(store);
        (show(&dir).unwrap(), dir)
    } else {
        (work, dir)
    };
    let reviewed = run(&dir, &work.authorization).await.unwrap();
    let [
        ..,
        Event::Reviewing { session },
        Event::Reviewed { reviewer, .. },
    ] = reviewed.events.as_slice()
    else {
        panic!("missing pinned reviewer");
    };
    assert_eq!(session, &reviewer.session);
    let task = reviewed.plan.task;
    let options = OpenOptions {
        root: dir.join("draft/fix/tree"),
        state_dir: dir.join("reviewer"),
        target: Target::Existing(session.parse().unwrap()),
        allowed: task.files,
        allow_directories: false,
        profile: task.models.inspector(true),
        pause_after_tool: false,
    };
    let context = Session::context(options, 256 * 1024, None).await.unwrap();
    let input: serde_json::Value = serde_json::from_slice(&context.input).unwrap();
    let user = input["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "user")
        .unwrap();
    let prompt = user["content"].as_str().unwrap();
    assert!(prompt.contains(&task.goal));
    assert!(prompt.contains(r#""file""#) && prompt.contains("[1,1]"));
    let wire = std::str::from_utf8(&context.input).unwrap();
    assert!(!wire.contains(rationale));
    assert_eq!(wire.contains(question), legacy);
    assert_eq!(wire.contains("without introducing a regression"), !legacy);
}

#[tokio::test]
async fn interrupted_discard_resumes_only_the_original_decision() {
    if let Some(path) = env::var_os("KAJI_WORK_DIR") {
        discard(Path::new(&path), &env::var("KAJI_WORK_DISCARD").unwrap()).unwrap();
        panic!("did not interrupt discard");
    }
    let (tmp, repo) = workflow::tests::fixture();
    let dir = tmp.path().join("work");
    let work = plan(&repo, &dir, recorded()).unwrap();
    let reviewed = run(&dir, &work.authorization).await.unwrap();
    let digest = &reviewed.digest;
    // Stop after parent intent, child discard and child cleanup in turn.
    for (key, cut, revision) in [
        ("KAJI_TEST_CUT", "after-9", 7),
        ("KAJI_TEST_CUT", "after-8", 8),
        ("KAJI_WORK_CUT", "discarded", 9),
    ] {
        let out = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "fix::work::tests::interrupted_discard_resumes_only_the_original_decision",
            ])
            .env("KAJI_WORK_DIR", &dir)
            .env("KAJI_WORK_DISCARD", digest)
            .env(key, cut)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(71), "{cut} {out:?}");
        let pending = show(&dir).unwrap();
        assert_eq!(pending.events.len(), 8);
        assert_eq!(pending.fix.unwrap().revision, revision);
        assert!(accept(&dir, digest).is_err());
        assert!(discard(&dir, &pending.digest).is_err());
    }
    let done = discard(&dir, digest).unwrap();
    assert_eq!(done.events.len(), 9);
    assert!(done.accepted_patch().is_err());
    assert!(!dir.join("draft/fix/tree").exists());
    assert_eq!(discard(&dir, digest).unwrap().digest, done.digest);
}

#[tokio::test]
async fn restart_at_each_child_boundary_keeps_one_edit_and_one_test_pair() {
    if let Some(path) = env::var_os("KAJI_WORK_DIR") {
        let dir = Path::new(&path);
        let work = show(dir).unwrap();
        if let Ok(digest) = env::var("KAJI_WORK_ACCEPT") {
            accept(dir, &digest).unwrap();
        } else {
            run(dir, &work.authorization).await.unwrap();
        }
        panic!("did not reach the requested boundary");
    }
    for mode in [EditScope::Single, EditScope::Batch, EditScope::Files] {
        restart_work(mode, false).await;
    }
    restart_work(EditScope::Files, true).await;
    restart_work(EditScope::Create, true).await;
}

async fn restart_work(mode: EditScope, gated: bool) {
    let (tmp, repo) = if mode == EditScope::Files {
        workflow::tests::fixture_with_extra()
    } else {
        workflow::tests::fixture()
    };
    let dir = tmp.path().join("work");
    let mut task = recorded();
    let Models::Recorded {
        lead,
        edit,
        reviewer,
    } = &mut task.models
    else {
        unreachable!()
    };
    if mode == EditScope::Files {
        task.files.push("extra".into());
        task.editable = task.files.clone();
        let code = r#"{ let a = kaji.file("file").await?; let b = kaji.file("extra").await?; Ok([kaji.read_at(a,1,1).await?,kaji.read_at(b,1,1).await?]) }"#;
        lead[0].calls[0].2 = json!({"source":code}).to_string();
        reviewer[0].calls = lead[0].calls.clone();
        lead[1].text =
            json!({"files":task.files,"change":"Correct both labels","review":"Check both."})
                .to_string();
        *edit = json!({"files":[[{"before":"wrong","after":"right"}],[{"before":"old","after":"new"}]]}).to_string();
    } else if mode == EditScope::Create {
        task.editable = vec!["label".into()];
        task.argv[3] = "label".into();
        lead[1].text = json!({"file":"label","change":"Add the label","review":"Check the label."})
            .to_string();
        *edit = json!({"content":"right\n"}).to_string();
        let code = r#"{ let f = kaji.file("label").await?; Ok(kaji.read_at(f,1,1).await?) }"#;
        reviewer[0].calls[0].2 = json!({"source":code}).to_string();
    } else if mode == EditScope::Batch {
        *edit = json!({"edits":[
            {"before":"wr","after":"ri"},
            {"before":"ong","after":"ght"}
        ]})
        .to_string();
    }
    let board = tmp.path().join("board");
    let team_bound = matches!(mode, EditScope::Files | EditScope::Create);
    let work = if team_bound {
        team::create(
            &board,
            serde_json::from_value(json!({
                "id":"start","lead":"lee","peers":["ada"],"attempts":1,
                "tasks":[{"id":"a","requires":[]}]
            }))
            .unwrap(),
        )
        .unwrap();
        fund_and_claim(&board);
        if gated {
            plan_for_team_approval(&repo, &dir, task, mode, &board, "a")
        } else {
            plan_for_team(&repo, &dir, task, mode, &board, "a")
        }
    } else {
        prepare_plan(&repo, &dir, task, mode, None)
    }
    .unwrap();
    let revoked = CancellationToken::new();
    revoked.cancel();
    assert!(
        run_with_revocation(&dir, &work.authorization, revoked)
            .await
            .is_err()
    );
    assert!(!dir.join("lead").exists());
    if team_bound {
        assert_eq!(team::show(&board).unwrap().revision, 3);
    }
    let cut = |stage: &str, accept: Option<&str>| {
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.args([
            "--exact",
            concat!(
                module_path!(),
                "::restart_at_each_child_boundary_keeps_one_edit_and_one_test_pair"
            )
            .split_once("::")
            .unwrap()
            .1,
            "--nocapture",
        ])
        .env("KAJI_WORK_DIR", &dir)
        .env("KAJI_WORK_CUT", stage);
        if stage == "after-10" {
            cmd.env("KAJI_TEST_CUT", stage);
        }
        if let Some(digest) = accept {
            cmd.env("KAJI_WORK_ACCEPT", digest);
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(71), "{stage} {out:?}");
    };
    for (i, stage) in [
        "investigating",
        "assigned",
        "drafted",
        "proposed",
        "verified",
        "reviewing",
        "reviewed",
    ]
    .iter()
    .enumerate()
    {
        if gated && *stage == "verified" {
            let pending = run(&dir, &work.authorization).await.unwrap();
            submit_and_approve(&dir, &board, &pending);
            cut("team_approved", None);
            assert_eq!(show(&dir).unwrap().digest, pending.digest);
        }
        cut(stage, None);
        let pinned = gated && i >= 4;
        assert_eq!(show(&dir).unwrap().events.len(), i + usize::from(pinned));
        // The cut is before the parent commit, after any child effects.
        let observed = usage(&dir).await.unwrap();
        assert_eq!(
            observed.total.reservations,
            [0, 2, 2, 3, 3, 3, 5][i],
            "{stage}"
        );
        assert_eq!(observed.total.outstanding, 0);
        if team_bound {
            let current = team::show(&board).unwrap();
            assert_eq!(current.revision, if pinned { 6 } else { 4 });
            assert_eq!(current.remaining_models.unwrap().requests, 0);
        }
    }
    let reviewed = run(&dir, &work.authorization).await.unwrap();
    let digest = &reviewed.digest;
    assert_eq!(reviewed.events.len(), 7 + usize::from(gated));
    if gated {
        // Exit after the parent intent, then recover the outstanding child.
        cut("after-10", Some(digest));
        assert!(matches!(
            show(&dir).unwrap().events.last(),
            Some(Event::Accepting { .. })
        ));
    }
    cut("accepted", Some(digest));
    let pending = show(&dir).unwrap();
    assert_eq!(usage(&dir).await.unwrap().total.reservations, 5);
    assert!(pending.accepted_patch().is_err());
    assert!(pending.fix.unwrap().accepted_patch().is_ok());
    if gated {
        // No new effect is required once the child accepted. A later board
        // release cannot prevent recovery of that existing receipt.
        team_send(
            &board,
            "lee",
            json!({"type":"release","task":"a","epoch":1}),
        );
    }
    let accepted = accept(&dir, digest).unwrap();
    let patch = accepted.accepted_patch().unwrap();
    if mode == EditScope::Create {
        assert!(patch.contains("+++ b/label\n@@ -0,0 +1,1 @@\n+right\n"));
        assert!(!repo.join("label").exists());
    } else {
        assert!(patch.contains("-wrong\n+right\n"));
    }
    assert_eq!(patch.contains("-old\n+new\n"), mode == EditScope::Files);
    assert_eq!(accept(&dir, digest).unwrap().digest, accepted.digest);
    assert_eq!(accepted.events.len(), 9 + usize::from(gated));
    let steps = accepted.fix.unwrap();
    assert!(matches!(
        steps.steps(),
        [
            Step::Preparing { .. },
            Step::Proposed { .. },
            Step::TestingBase,
            Step::Baseline { .. },
            Step::Applying,
            Step::TestingCandidate,
            Step::Candidate { .. },
            Step::Accepted
        ]
    ));
    let (_, rows) = Store::inspect(&dir.join("draft"), "kaji/edit/1").unwrap();
    assert_eq!(rows.len(), 3);
    for role in ["lead", "reviewer"] {
        let v = serde_json::to_value(show(&dir).unwrap()).unwrap();
        let result = v["events"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|e| e.get(role))
            .unwrap();
        assert_eq!(result["attempts"], 2);
        assert_eq!(result["input_tokens"], 80);
    }
}
