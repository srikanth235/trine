"""Restore between two fresh, disposable Trine instances as a paired agent.

The packaged KVM server listens on 7485. The standalone container server
listens on 7486, with its data directory passed as TRINE_DATA_DIR. Both can
read TRINE_TEST_BACKUP, a fresh repository. For a `trine backup-vault` of 256 MiB give
its password in TRINE_TEST_VAULT_PASSWORD.
"""
import argparse
import os

import standalone as trial


def select(runtime, data):
    trial.port = 7485 if runtime == "kvm" else 7486
    if runtime == "kvm":
        for key in ("TRINE_DATA_DIR", "TRINE_ISOLATION", "TRINE_STANDALONE"):
            os.environ.pop(key, None)
    else:
        os.environ.update(TRINE_DATA_DIR=data, TRINE_ISOLATION=runtime, TRINE_STANDALONE="1")
    state = trial.set_up()
    print("Using", state["runtime"], state["copy_format"], flush=True)
    assert state["runtime"] == runtime and not state["simulated"]
    assert state["disk_limit_enforced"]
    trial.image_quota(state)
    assert set(state["restore_formats"]) == {"ext4", "volume_tar"}


def exercise(source, destination):
    assert (source == "kvm") != (destination == "kvm")
    data = os.environ["TRINE_DATA_DIR"]
    app = "miniflux"
    marker = f"Restored from {source} to {destination}"
    select(source, data)
    vault = os.environ.get("TRINE_TEST_VAULT_PASSWORD")
    keys = {"server_password": vault} if vault else {}
    trial.install()
    try:
        trial.categories(marker)
        if source != "kvm":
            trial.disk_probe(512)
        trial.back_up_to(os.environ["TRINE_TEST_BACKUP"], keys, vault=bool(vault))
        if vault:
            trial.vault_quota()
            quota = trial.ask("readiness")["storage"]["backup"]
            assert quota["enforced"] and quota["used_mib"] > 0 and quota["limit_mib"] == 192
            print("Verified a real backup to a capped remote REST repository.", flush=True)
        repo = trial.ask("status")["backup"]["to"]
        password = trial.change("show_backup_password")["told"]["text"]
    finally:
        trial.change("stop", app=app)

    select(destination, data)
    result = trial.change("restore_isolated", to=repo,
                          typed={"password": password, **(keys and {"server_user": "trine", **keys})})
    assert any("Converted" in step["text"] for step in result["steps"])
    kit = trial.ask("recovery_kit")["apps"][app]
    assert kit["isolated"] and not kit["restored_data_confirmed"]
    if destination != "kvm":
        trial.disk_probe(512)
    assert marker in {c["title"] for c in trial.categories()}
    print(f"Verified {source} -> {destination} with Miniflux and PostgreSQL in isolation.", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for label in ("source", "destination"):
        parser.add_argument(label, choices=("kvm", "docker", "podman"))
    args = parser.parse_args()
    exercise(args.source, args.destination)
