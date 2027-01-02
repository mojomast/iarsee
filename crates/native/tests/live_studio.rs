#![cfg(not(target_family = "wasm"))]

use iarsee_direct::{fingerprint, inspect};
use iarsee_native::{
    EndReason, Event, Service,
    studio::{Phase, Request, Snapshot},
};
use iarsee_studio::{Editor, Project, Session, bundled_project, export, live::Edit, review};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::ErrorKind,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, time::sleep};

const CHILD_DIR: &str = "IARSEE_LIVE_STUDIO_CHILD_DIR";

async fn wait_for<T>(what: &str, mut poll: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        sleep(Duration::from_millis(5)).await;
    }
}

// Publish complete setup data and comparison markers only. Projects, approvals
// and edits must travel over the authenticated room connection.
fn publish(dir: &Path, name: &str, value: &str) {
    let staging = dir.join(format!("{name}.tmp"));
    fs::write(&staging, value).unwrap();
    fs::rename(staging, dir.join(name)).unwrap();
}

async fn read_marker(dir: &Path, name: &str) -> String {
    let path = dir.join(name);
    wait_for(name, || match fs::read_to_string(&path) {
        Ok(value) => Some(value),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => panic!("reading {name}: {e}"),
    })
    .await
}

async fn next(service: &mut Service) -> Event {
    wait_for("room event", || service.poll()).await
}

async fn snapshot(service: &mut Service) -> Box<Snapshot> {
    match next(service).await {
        Event::Studio(Some(state)) => state,
        Event::StudioError(error) => panic!("Studio error: {error}"),
        Event::Ended(reason) => panic!("unexpected room end: {reason}"),
        _ => panic!("expected a Studio snapshot"),
    }
}

async fn pair(service: &mut Service, dir: &Path, host: bool, name: &str) -> [u8; 32] {
    let peer = if host { "guest" } else { "host" };
    let card = read_marker(dir, peer).await;
    let remote = fingerprint(&card).unwrap();
    let local = service.device_pin().unwrap();
    assert_ne!(local, remote);
    let invite = if host {
        service.host("host", "127.0.0.1", &card).unwrap();
        let Event::Invitation(invite) = next(service).await else {
            panic!("expected invitation");
        };
        publish(dir, name, &invite);
        invite
    } else {
        read_marker(dir, name).await
    };
    let (addr, creator, recipient) = inspect(&invite).unwrap();
    assert!(addr.ip().is_loopback());
    if host {
        assert_eq!((creator, recipient), (local, remote));
    } else {
        assert_eq!((creator, recipient), (remote, local));
        service.join("guest", &invite).unwrap();
    }
    assert!(matches!(next(service).await, Event::Connected(who) if who == peer));
    let binding = service.session_binding().unwrap();
    assert_eq!((binding.local_pin, binding.peer_pin), (local, remote));
    assert_eq!(
        binding.room,
        <[u8; 32]>::from(Sha256::digest(invite.as_bytes()))
    );
    assert!(service.paint(0, 0, 1).is_err());
    assert!(service.add_item("denied").is_err());
    binding.room
}

fn increment() -> Request {
    Request::Edit(Edit::Increment { control: 1 })
}

async fn denied(service: &mut Service, instance: [u8; 16], request: Request) {
    if service.studio(Some(instance), request).is_ok() {
        assert!(matches!(next(service).await, Event::StudioError(e) if !e.is_empty()));
    }
}

async fn offer(
    service: &mut Service,
    dir: &Path,
    marker: &str,
    proposal: Option<&Project>,
) -> Box<Snapshot> {
    if let Some(project) = proposal {
        service
            .studio(None, Request::Share(project.clone()))
            .unwrap();
    }
    let state = snapshot(service).await;
    assert!(state.view.is_none());
    assert_eq!(state.progress, [0, 0]);
    let bytes = export(&state.project).unwrap();
    let identity = format!(
        "{:?}:{:?}:{:x}",
        state.instance,
        state.digest,
        Sha256::digest(bytes)
    );
    if let Some(project) = proposal {
        assert!(matches!(state.phase, Phase::Offered));
        assert_eq!(&state.project, project);
        denied(service, state.instance, increment()).await;
        publish(dir, marker, &identity);
    } else {
        assert!(matches!(state.phase, Phase::Review));
        assert_eq!(read_marker(dir, marker).await, identity);
        let report = review::inspect(&state.project).unwrap();
        assert!(report.contains(&state.project.title));
        denied(service, state.instance, increment()).await;
    }
    state
}

async fn active(
    service: &mut Service,
    offer: &Snapshot,
    progress: [u64; 2],
    count: &str,
    votes: &str,
) {
    let state = snapshot(service).await;
    assert!(matches!(state.phase, Phase::Active));
    assert_eq!(state.instance, offer.instance);
    assert_eq!(state.digest, offer.digest);
    assert_eq!(state.project, offer.project);
    assert_eq!(state.progress, progress);
    let mut expected = Session::new(&offer.project).unwrap().view();
    expected.controls[1].value = count.into();
    expected.controls[2].value = votes.into();
    assert_eq!(state.view, Some(expected));
}

async fn approve(service: &mut Service, offer: &Snapshot) {
    if matches!(offer.phase, Phase::Review) {
        service
            .studio(Some(offer.instance), Request::Approve)
            .unwrap();
    }
    active(service, offer, [0, 0], "0", "Park: 0, Lake: 0").await;
}

fn original() -> Project {
    let mut editor = Editor::remix(
        &bundled_project(),
        "Host",
        "bundled:community-poll-v1",
        "CC0-1.0",
    )
    .unwrap();
    editor.set_appearance("Club picnic", "#387551").unwrap();
    editor.set_counter_step("counter", 3).unwrap();
    editor
        .set_poll_options("poll", vec!["Park".into(), "Lake".into()])
        .unwrap();
    editor.offer_cc0();
    editor.project().clone()
}

fn remix(received: &Project) -> Project {
    let mut reviewed = Vec::new();
    let mut editor = Editor::reviewed_remix(received, "Guest", |claim| {
        reviewed.push(claim.clone());
        Ok(claim.license == "CC0-1.0")
    })
    .unwrap();
    assert_eq!(reviewed, received.lineage);
    editor.set_appearance("Return picnic", "#456789").unwrap();
    editor.set_counter_step("counter", 5).unwrap();
    editor.project().clone()
}

async fn workspace_roundtrip(service: &mut Service, host: bool) {
    use iarsee_workspaces::{
        Application, BundledTemplate, Panel, RecipePosition, Theme, WorkspaceRecipe,
    };
    let binding = service.session_binding().unwrap();
    let mut recipe = WorkspaceRecipe::from_preset(BundledTemplate::CreativeStudio);
    recipe.set_theme(Theme::Terminal).unwrap();
    recipe
        .move_panel(
            Panel::Application(Application::PixelBoard),
            RecipePosition::Primary(0),
        )
        .unwrap();
    if host {
        service.share_workspace(binding, recipe.template()).unwrap();
    } else {
        let Event::Workspace(received) = next(service).await else {
            panic!("missing layout")
        };
        assert_eq!(&received, recipe.template());
        recipe = WorkspaceRecipe::from_template(received);
    }
    recipe.set_theme(Theme::Classic).unwrap();
    if host {
        let Event::Workspace(returned) = next(service).await else {
            panic!("missing variation")
        };
        assert_eq!(&returned, recipe.template());
    } else {
        service.share_workspace(binding, recipe.template()).unwrap();
    }
    assert!(service.paint(0, 0, 1).is_err());
    assert!(service.add_item("still disabled").is_err());
}

async fn exercise(dir: &Path, host: bool) {
    let mut service = Service::new(&Handle::current());
    publish(
        dir,
        if host { "host" } else { "guest" },
        &service.card().unwrap(),
    );
    let room = pair(&mut service, dir, host, "invite").await;
    let original_binding = service.session_binding().unwrap();
    workspace_roundtrip(&mut service, host).await;
    let source = host.then(original);
    let first = offer(&mut service, dir, "original", source.as_ref()).await;
    assert_eq!(first.project.title, "Club picnic");
    approve(&mut service, &first).await;

    // Both processes check each view; an actor responds only after polling it.
    let id = Some(first.instance);
    let vote = |option| Request::Edit(Edit::Vote { control: 2, option });
    for (by_host, request, progress, count, votes) in [
        (true, vote(0), [1, 0], "0", "Park: 1, Lake: 0"),
        (false, vote(1), [1, 1], "0", "Park: 1, Lake: 1"),
        (false, increment(), [1, 2], "3", "Park: 1, Lake: 1"),
        (true, vote(1), [2, 2], "3", "Park: 0, Lake: 2"),
    ] {
        if host == by_host {
            service.studio(id, request).unwrap();
        }
        active(&mut service, &first, progress, count, votes).await;
    }
    if !host {
        service.studio(id, Request::Stop).unwrap();
    }
    assert!(matches!(next(&mut service).await, Event::Studio(None)));

    let fork = (!host).then(|| remix(&first.project));
    if !host {
        denied(&mut service, first.instance, increment()).await;
    }
    let reverse = offer(&mut service, dir, "reverse", fork.as_ref()).await;
    assert_ne!(reverse.instance, first.instance);
    assert_ne!(reverse.digest, first.digest);
    assert_ne!(reverse.project.id, first.project.id);
    assert_eq!(reverse.project.title, "Return picnic");
    assert_eq!(
        reverse.project.parent.as_ref().unwrap().id,
        first.project.id
    );
    let (author, ancestors) = reverse.project.lineage.split_last().unwrap();
    assert_eq!(ancestors, first.project.lineage.as_slice());
    assert_eq!(author.author, "Guest");
    if host {
        assert_eq!(source.as_ref().unwrap(), &first.project);
        denied(&mut service, first.instance, Request::Approve).await;
    }
    approve(&mut service, &reverse).await;
    if host {
        denied(&mut service, first.instance, increment()).await;
        denied(&mut service, first.instance, Request::Stop).await;
        service.studio(Some(reverse.instance), increment()).unwrap();
    }
    active(&mut service, &reverse, [1, 0], "5", "Park: 0, Lake: 0").await;

    // Leave while the remix is active. Pair the same devices again and share
    // the identical project: the old approval and counter must not carry over.
    if host {
        assert!(matches!(
            next(&mut service).await,
            Event::Ended(EndReason::PeerLeft)
        ));
    } else {
        service.leave();
    }
    assert!(service.session_binding().is_none());
    assert_ne!(pair(&mut service, dir, host, "reinvite").await, room);
    assert!(
        service
            .share_workspace(
                original_binding,
                &iarsee_workspaces::BundledTemplate::Classic.template()
            )
            .is_err()
    );
    denied(&mut service, reverse.instance, increment()).await;
    if host {
        publish(dir, "repaired", "ready");
    } else {
        read_marker(dir, "repaired").await;
    }
    let fresh = offer(&mut service, dir, "fresh", fork.as_ref()).await;
    assert_eq!(fresh.project, reverse.project);
    assert_eq!(fresh.digest, reverse.digest);
    assert_ne!(fresh.instance, reverse.instance);
    if host {
        denied(&mut service, reverse.instance, Request::Approve).await;
    }
    approve(&mut service, &fresh).await;
    if host {
        read_marker(dir, "active").await;
        service.studio(Some(fresh.instance), Request::Stop).unwrap();
    } else {
        denied(&mut service, reverse.instance, increment()).await;
        publish(dir, "active", "ready");
    }
    assert!(matches!(next(&mut service).await, Event::Studio(None)));
    service.leave();
}

struct Guest(Child);

impl Drop for Guest {
    fn drop(&mut self) {
        // Also reap on assertion failure or timeout, before the directory goes away.
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = self.0.kill();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !matches!(self.0.try_wait(), Ok(Some(_))) {
            if Instant::now() >= deadline {
                eprintln!("could not reap the Studio guest after termination");
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[tokio::test]
async fn two_process_live_studio() {
    if let Some(dir) = env::var_os(CHILD_DIR) {
        exercise(Path::new(&dir), false).await;
        return;
    }
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let mut guest = Guest(
        Command::new(env::current_exe().unwrap())
            .args(["--exact", "two_process_live_studio"])
            .env(CHILD_DIR, dir.path())
            .stdin(Stdio::null())
            .spawn()
            .unwrap(),
    );
    exercise(dir.path(), true).await;
    let status = wait_for("guest exit", || guest.0.try_wait().unwrap()).await;
    assert!(status.success(), "guest failed: {status}");
}
