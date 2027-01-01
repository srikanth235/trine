# Runs a command on a terminal of its own and answers what the owner is asked: the password, the
# backup password (in BACKUP), what opens a rest-server (in KEYS) and "Go ahead?".
import json, os, pty, sys
pid, terminal = pty.fork()
if pid == 0:
    os.execvp(sys.argv[2], sys.argv[2:])
keys = json.loads(os.environ.get("KEYS", "{}"))
answers = {b"password: ": sys.argv[1], b"showed: ": os.environ.get("BACKUP", ""), b"[y/N] ": "y",
           b"calls it trine. Type none if it doesn't ask: ": keys.get("server_user"),
           b"The password there. Type none if it doesn't ask: ": keys.get("server_password")}
seen = b""
while True:
    try:
        some = os.read(terminal, 1024)
    except OSError:
        break
    seen += some
    sys.stdout.write(some.decode(errors="replace"))
    for question, answer in answers.items():
        if seen.endswith(question):
            os.write(terminal, (answer + "\n").encode())
            seen = b""
sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))
