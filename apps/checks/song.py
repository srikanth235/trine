"""Puts a made-up song of two seconds into a shared folder: song.py FOLDER PATH"""
import math, pathlib, struct, sys, wave

path = pathlib.Path("/var/lib/trine/folders", sys.argv[1], "data/files", sys.argv[2])
path.parent.mkdir(parents=True, exist_ok=True)
with wave.open(str(path), "wb") as song:
    song.setnchannels(1)
    song.setsampwidth(2)
    song.setframerate(8000)
    song.writeframes(b"".join(struct.pack("<h", int(9000 * math.sin(n / 3))) for n in range(16000)))
