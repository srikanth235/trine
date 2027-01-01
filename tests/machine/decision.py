"""Owner side of the disposable VM fixtures. Check the exact requested action before confirming."""
import json
import sys
from pathlib import Path


def decision(change, args, secrets):
    if change["state"] != "waiting" or change["by"]["is"] != "agent":
        raise ValueError("Expected a pending agent request")
    action = change["action"]
    expected = args[0].replace("-", "_")
    if expected == "undo":
        if change["undoes"] != int(args[1]):
            raise ValueError("Unexpected undo target")
    elif expected == "apply":
        if action != {"do": "apply", "file": Path(args[1]).read_text()}:
            raise ValueError("Unexpected application file")
    else:
        target = {"do": expected}
        if expected == "backup_to":
            target["to"] = args[1]
        elif expected != "backup":
            target["app"] = args[1]
        if expected == "restore":
            target["copy"] = args[2]
        if action != target:
            raise ValueError("Unexpected action")
    preview = change["preview"]
    if set(preview["asks"]) != set(secrets):
        raise ValueError("Unexpected secret inputs")
    review = preview["review"]
    return {"op": "approve", "id": change["id"], "digest": review["digest"],
            "confirm_text": review["confirm_text"], "secrets": secrets}


if __name__ == "__main__":
    print(json.dumps(decision(json.load(sys.stdin), sys.argv[2:], json.loads(sys.argv[1]))))
