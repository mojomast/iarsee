"""Offline local checkpoints (Python 3.11+). Dry run unless --run is supplied.

Pass --independence PATH FULL_SHA and/or --renaissance PATH FULL_SHA.
An optional --independence-base or --renaissance-base (full ancestor SHA)
focuses standalone checks on changed crates and their transitive consumers.
All other gates remain mandatory. Only clean integration worktrees qualify.
Evidence goes under the first checkout's target/wave-evidence. No CI dispatch,
desktop input, capture, OS vault test or physical qualification.
"""
import argparse
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import time
import tomllib
import uuid


PY = (sys.executable, "-I", "-S", "-B")
BRANCHES = ("independence", "renaissance")
PY_TESTS = ("lan_evidence", "packaged_sdk", "portable_core", "linux_package", "macos_bundle")
RN_TESTS = ("candidate_evidence", "renaissance_themes", "renaissance_roadmap")
TIMEOUTS = ("stalled_partial_frame_preserves_the_interrupted_pair",
            "missing_receipt_times_out_even_with_peer_heartbeats")
SANDBOX = "portable_examples_run_in_appcontainer_and_stop_on_drop"

# Individual component observations only; never infer integrated step completion.
JOURNEYS = {
    "independence": {
        "1-3": ["explicitly_saved_profiles_survive_restart_without_connecting"],
        "4-5": ["two_process_room"],
        "6-7": ["live_builder_walkthrough", "studio_return"],
        "8-9": ["two_process_live_studio"],
        "10-11": ["either_revocation_or_regrant_consumes_pending_and_preserves_previous_display"],
        "12-16": ["workspace_survives_alternating_disconnects_and_exports_only_the_layout",
                  "returning_creator_recovers_reversed_history_from_a_retaining_peer"],
        "17-18": ["nonoverlapping_clients_exchange_through_registered_services"],
        "19": ["delivery_across_one_shot_service_restarts"],
        "20-21": ["nonoverlapping_clients_recover_lost_reply_ack_through_registered_service",
                  "nonoverlapping_clients_recheck_after_discarding_service_ack_result"],
        "22-23": ["two_process_live_studio_recovery", "restart_never_restores_app_grants"],
        "24-27": ["separate_process_template_handoff",
                  "exported_options_round_trip_without_grants_and_revert_to_imported_values"],
    },
    "renaissance": {
        "1": ["explicitly_saved_profiles_survive_restart_without_connecting"],
        "2": ["separate_process_template_handoff"],
        "3": ["roles_and_capabilities_are_both_required"],
        "4": ["bootstrap_needs_an_exact_independent_roster_and_supported_version"],
        "5": ["search_rechecks_visibility_after_generation_change_and_removal"],
        "6-8": ["live_builder_walkthrough"],
        "9": ["three_replicas_agree_after_withdrawal_retries_and_revote"],
        "10": ["compare_exposes_a_license_only_change_and_rejects_terminal_controls"],
        "11": ["two_process_live_studio"],
        "12": ["changing_permissions_invalidates_all_and_only_that_slots_pending_work"],
        "13": ["studio_return"],
        "14": ["explicit_remix_is_undoable_and_preserves_the_source_claim"],
        "15": ["sprite_is_bounded_and_game_only", "both_policies_required_twice_and_denials_do_not_charge"],
        "16": ["only_counts_leave_poll_and_pending_reviews_share_quota", "cannot_retarget_regrant_or_forward"],
        "17": ["permission_focus_and_mute_each_cut_off_a_held_press"],
        "18": ["two_process_live_studio_recovery"],
        "19": ["both_survivors_restart_after_removal"],
        "20-21": ["separate_process_template_handoff", "a_separately_accepted_copy_starts_pending",
                  "exported_options_round_trip_without_grants_and_revert_to_imported_values"],
    },
}


def git(root, *args):
    return subprocess.check_output(["git", "-C", root, *args]).decode("utf-8").rstrip("\n")


def binding(root, name, sha):
    if not re.fullmatch("[a-f0-9]{40}", sha):
        raise ValueError("full lowercase Git SHA required")
    if Path(git(root, "rev-parse", "--show-toplevel")).resolve() != root:
        raise ValueError(f"expected checkout root: {root}")
    branch = git(root, "branch", "--show-current")
    actual = git(root, "rev-parse", "HEAD")
    dirty = git(root, "status", "--porcelain=v1", "--untracked-files=all",
                "--ignore-submodules=none")
    if branch != f"integration/{name}" or actual != sha or dirty:
        raise ValueError(f"{root}: {branch} {actual} dirty={bool(dirty)}; expected clean integration/{name} {sha}")
    return {"sha": actual, "branch": branch, "dirty": False}


def dependencies(root):
    """Read local path edges, including dev, build and target-specific dependencies."""
    graph = {}
    for file in git(root, "ls-files", "-z", "*Cargo.toml").split("\0"):
        if not file:
            continue
        manifest = root / file
        edges = graph[manifest.parent.relative_to(root).as_posix()] = set()
        doc = tomllib.loads(manifest.read_text(encoding="utf-8"))
        for section in [doc, *doc.get("target", {}).values()]:
            for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
                for spec in section.get(kind, {}).values():
                    if isinstance(spec, dict) and "path" in spec:
                        dep = (manifest.parent / spec["path"]).resolve()
                        edges.add(dep.relative_to(root).as_posix())
    return graph


def affected(graph, changes):
    """Unknown/shared inputs conservatively invalidate every standalone crate."""
    selected = set()
    for path in changes:
        owners = [key for key in graph if path.startswith(key + "/")]
        if owners:
            selected.add(max(owners, key=len))
        elif not path.startswith(("src/", "docs/")) and not path.endswith(".md"):
            return None
    while True:
        expanded = selected | {key for key, deps in graph.items() if deps & selected}
        if expanded == selected:
            return sorted(selected - {".", "sdk/beacon"})
        selected = expanded


def plan(root, name, sha, base):
    state = binding(root, name, sha)
    selected = None
    if base:
        if not re.fullmatch("[a-f0-9]{40}", base):
            raise ValueError("full base SHA required")
        git(root, "merge-base", "--is-ancestor", base, sha)
        paths = git(root, "diff", "--no-renames", "--name-only", "-z", base, sha)
        selected = affected(dependencies(root), filter(None, paths.split("\0")))
    target = root / "target" / "wave-build" / name
    gates = []

    def add(label, *args):
        gates.append({"gate": label, "argv": list(map(str, args)), "status": "pending"})

    add("diff", "git", "diff", "--check", base or sha + "^", sha)
    add("rust", "rustc", "-Vv")
    add("cargo", "cargo", "-V")
    for test in PY_TESTS + (RN_TESTS if name == "renaissance" else ()):
        add(test, *PY, f"scripts/test_{test}.py")
    if (root / "scripts/test_wave.py").is_file():
        add("wave", *PY, "scripts/test_wave.py")
    if selected is None:
        add("standalone", *PY, "scripts/check_independence.py", "--offline", "--target-dir", target)
    else:
        for key in selected:
            manifest = ("--manifest-path", f"{key}/Cargo.toml")
            add(f"{key}:fmt", "cargo", "fmt", *manifest, "--", "--check")
            for action in ("clippy", "test"):
                flags = ("--", "-D", "warnings") if action == "clippy" else ()
                add(f"{key}:{action}", "cargo", action, *manifest, "--locked", "--offline",
                    "--all-targets", "-j1", *flags)
    locked = ("--locked", "--offline", "-j1")
    add("timeouts", "cargo", "test", *locked, "--manifest-path", "crates/native/Cargo.toml",
        "--test", "rooms", "--", "--ignored", "--test-threads=1", *TIMEOUTS)
    add("beacon", "cargo", "test", *locked, "--manifest-path", "sdk/beacon/Cargo.toml")
    if name == "renaissance":
        for example in ("shared_boards", "shared_decisions", "assistant_preview"):
            crate = "crates/studio" if example == "assistant_preview" else "sdk"
            add(example, "cargo", "run", *locked, "--manifest-path", f"{crate}/Cargo.toml",
                "--example", example)
        add("transfer", "cargo", "test", *locked, "--manifest-path", "sdk/Cargo.toml",
            "--lib", "transfer::tests")
    add("desktop-fmt", "cargo", "fmt", "--check")
    add("desktop-clippy", "cargo", "clippy", *locked, "--all-targets", "--", "-D", "warnings")
    add("desktop-test", "cargo", "test", *locked)
    if os.name == "nt":
        add("sdk-examples", "cargo", "build", *locked, "--release", "--examples",
            "--manifest-path", "sdk/Cargo.toml")
        add("appcontainer", "cargo", "test", *locked, SANDBOX, "--", "--ignored")
    add("studio-build", "cargo", "build", *locked, "--manifest-path", "crates/studio/Cargo.toml",
        "--bin", "iarsee-studio")
    add("studio-return", *PY, Path(__file__).resolve(), "--studio-return",
        target / "debug" / ("iarsee-studio.exe" if os.name == "nt" else "iarsee-studio"))
    return dict(name=name, root=str(root), before=state, base=base, target=str(target),
                standalone="all" if selected is None else selected, gates=gates,
                status="planned", hosted_ci="unverified", physical="unverified",
                continuous_journey="unverified")


def studio_return(binary, scratch):
    """Hand only project bytes between independent, noninteractive CLI processes."""
    author, guest = scratch / "author", scratch / "guest"
    author.mkdir()
    guest.mkdir()

    def invoke(folder, args, answers, expected):
        result = subprocess.run([binary, *args], input=answers, cwd=folder, text=True,
                                capture_output=True, timeout=30, check=True)
        if expected not in result.stdout:
            raise ValueError(f"{args[0]}: missing {expected}")
        return result.stdout

    invoke(author, ["build", "poll.json"],
           "yes\nremove poll\nadd poll slot\nStart time?\nEarly | Late\nlicense\nCC0-1.0\nsave\nyes\n",
           "Start time?")
    original = (author / "poll.json").read_bytes()
    (guest / "poll.json").write_bytes(original)
    refused = invoke(guest, ["receive", "poll.json"], "no\n", "No session run.")
    if "Local synthetic run:" in refused:
        raise ValueError("declined project ran")
    invoke(guest, ["edit", "poll.json", "variation.json"],
           "yes\nyes\nappearance\nReturn poll\n#334455\nsave\nyes\n", "Return poll")
    variation = (guest / "variation.json").read_bytes()
    source, remix = json.loads(original), json.loads(variation)
    if (remix["id"] == source["id"] or remix["parent"]["id"] != source["id"]
            or remix["lineage"][:-1] != source["lineage"] or remix["title"] != "Return poll"
            or (guest / "poll.json").read_bytes() != original):
        raise ValueError("remix changed original or lost provenance")
    (author / "variation.json").write_bytes(variation)
    invoke(author, ["receive", "variation.json"], "yes\n", "Early: 1, Late: 1")
    if (author / "poll.json").read_bytes() != original:
        raise ValueError("return changed original")
    print("CLI only: guest declined run, remixed; author approved returned poll")
    print("test studio_return ... ok")


def observations(log):
    return {match.group(1) for line in log.splitlines()
            if (match := re.fullmatch(r"test (?:\w+::)*(\w+) \.\.\. ok", line))}


def save(path, report):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    tmp.replace(path)


def run(item, directory, persist):
    root, target = Path(item["root"]), Path(item["target"])
    name, sha = item["name"], item["before"]["sha"]
    folder = directory / name
    folder.mkdir()
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_BUILD_JOBS="1",
               CARGO_NET_OFFLINE="true", CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0",
               CARGO_TERM_COLOR="never", IARSEE_NATIVE_TEST_DIR=str(target / "release/examples"),
               IARSEE_DATA_DIR=str(folder / "data"))
    for key in ("CARGO_BUILD_TARGET_DIR", "CARGO_BUILD_BUILD_DIR", "RUST_TEST_FORMAT",
                "RUST_TEST_NOCAPTURE", "IARSEE_TEST_OUTBOX_VAULT", "IARSEE_OUTBOX_CHILD"):
        env.pop(key, None)
    seen = {}
    item["status"] = "running"
    try:
        for index, gate in enumerate(item["gates"]):
            binding(root, name, sha)
            path = folder / f"{index:02}.log"
            gate.update(status="running", log=str(path), started=now())
            persist()
            start = time.monotonic()
            with path.open("xb") as stream:
                result = subprocess.run(gate["argv"], cwd=root, env=env, stdin=subprocess.DEVNULL,
                                        stdout=stream, stderr=subprocess.STDOUT)
            data = path.read_bytes()
            gate.update(seconds=round(time.monotonic() - start, 3), exit=result.returncode,
                        sha256=hashlib.sha256(data).hexdigest())
            passed = observations(data.decode("utf-8", "replace"))
            required = {"timeouts": TIMEOUTS, "appcontainer": [SANDBOX],
                        "transfer": JOURNEYS["renaissance"]["15"] + JOURNEYS["renaissance"]["16"],
                        "studio-return": ["studio_return"]}.get(gate["gate"], ())
            missing = sorted(set(required) - passed)
            if result.returncode or missing:
                gate.update(status="failed", missing=missing)
                raise ValueError(f"{gate['gate']} failed; see {path}")
            gate["status"] = "passed"
            seen.update({test: index for test in passed})
            persist()
        item["after"] = binding(root, name, sha)
        item["status"] = "passed"
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        item.update(status="failed", error=str(exc))
        print(exc, file=sys.stderr)
    finally:
        for gate in item["gates"]:
            if gate["status"] in ("pending", "running"):
                gate["status"] = "blocked" if gate["status"] == "pending" else "incomplete"
        item["component_observations_by_step"] = {
            step: {test: seen.get(test) for test in tests}
            for step, tests in JOURNEYS[name].items()
        }
        persist()


def now():
    return datetime.now(timezone.utc).isoformat()


def runner_digest():
    return hashlib.sha256(Path(__file__).read_bytes()).hexdigest()


@contextmanager
def exclusive(common):
    # OS releases the lock on exit, including an interrupted checkpoint.
    with (common / "wave.lock").open("a+b") as lock:
        if os.name == "nt":
            import msvcrt
            lock.seek(0)
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in BRANCHES:
        parser.add_argument("--" + name, nargs=2, metavar=("PATH", "SHA"))
        parser.add_argument("--" + name + "-base")
    parser.add_argument("--run", action="store_true")
    parser.add_argument("--studio-return", type=Path, help=argparse.SUPPRESS)
    args = vars(parser.parse_args())
    if args["studio_return"]:
        studio_return(args["studio_return"], Path(os.environ["IARSEE_DATA_DIR"]).parent)
        return 0
    items = []
    for name in BRANCHES:
        base = args[name + "_base"]
        if args[name]:
            root, sha = args[name]
            items.append(plan(Path(root).resolve(), name, sha, base))
        elif base:
            parser.error(f"--{name}-base requires --{name}")
    if not items:
        parser.error("specify at least one integration checkout")
    commons = {Path(git(i["root"], "rev-parse", "--path-format=absolute", "--git-common-dir")).resolve()
               for i in items}
    if len(commons) != 1:
        parser.error("expected worktrees of one repository")
    report = dict(started=now(), platform=platform.platform(), python=sys.version,
                  runner_sha256=runner_digest(),
                  dry_run=not args["run"], local=items,
                  observation_key="zero-based gate index; null = not observed; {} = no mapped probe")
    if not args["run"]:
        print(json.dumps(report, indent=2))
        return 0
    with exclusive(commons.pop()):
        directory = Path(items[0]["root"]) / "target/wave-evidence" / uuid.uuid4().hex
        directory.mkdir(parents=True)
        path = directory / "report.json"
        print(path, flush=True)
        save(path, report)
        for item in items:
            run(item, directory, lambda: save(path, report))
        # A worktree may have advanced while the other branch was building.
        for item in items:
            if item["status"] == "passed":
                try:
                    item["final"] = binding(Path(item["root"]), item["name"], item["before"]["sha"])
                    if runner_digest() != report["runner_sha256"]:
                        raise ValueError("checkpoint runner changed during execution")
                except (OSError, ValueError, subprocess.SubprocessError) as exc:
                    item.update(status="invalidated", error=str(exc))
                    print(exc, file=sys.stderr)
        report["finished"] = now()
        save(path, report)
    return int(any(i["status"] != "passed" for i in items))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
