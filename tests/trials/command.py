"""Types a Trine command as an agent does, and reads its answer."""
import json
import subprocess

# These take a word where the others take an option.
WORDS = {"wait": "id", "approve": "id", "join": "code"}


def typed(name, fields):
    """The words of the command, and what it reads."""
    line, read = [name.replace("_", "-")], None
    for field, value in fields.items():
        option = "--" + field.replace("_", "-")
        if value is None:
            continue
        if field == WORDS.get(name):
            line.append(str(value))
        elif field == "file":
            line.append(f"{option}=-")
            read = value
        elif value is True and field != "enabled":
            line.append(option)
        else:
            line.append(f"{option}={value if isinstance(value, str) else json.dumps(value)}")
    return line, read


def ask(program, command, fields, env, timeout=130):
    """Whether it was refused, and the answer. A change that waits or was put back is an answer too."""
    line, read = typed(command, fields)
    done = subprocess.run([program, *line, "--json"], input=read, env=env, text=True,
                          capture_output=True, timeout=timeout)
    if not done.stdout:
        raise RuntimeError(f"trine {command} said nothing: {done.stderr[:300]}")
    answer = json.loads(done.stdout)
    return done.returncode in (1, 2), answer["data"] if answer.get("reply") == "report" else answer
