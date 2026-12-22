# Runs a command on a terminal of its own and answers what the owner is asked: the password, the
# backup password (in BACKUP) and "Go ahead?".
import os, pty, sys
pid, terminal = pty.fork()
if pid == 0:
    os.execvp(sys.argv[2], sys.argv[2:])
answers = {b"password: ": sys.argv[1], b"showed: ": os.environ.get("BACKUP", ""), b"[y/N] ": "y"}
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
